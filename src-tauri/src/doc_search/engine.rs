//! The semantic half of docs search: a model that loads on first use and is
//! dropped after a few idle minutes, an in-memory copy of the chunk vectors
//! (only while the model is loaded), and the job that embeds chunks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::SqlitePool;

use super::embedder::{
    from_blob, passage_text, to_blob, BgeEmbedder, Embedder, MODEL_DIR, MODEL_NAME,
};
use super::llama_embedder::{LlamaEmbedder, GGUF_FILE};

pub const IDLE_UNLOAD: Duration = Duration::from_secs(5 * 60);
const BATCH_CPU: i64 = 16;
const BATCH_GPU: i64 = 64;
/// After a failed model load, wait this long before trying again.
const LOAD_RETRY: Duration = Duration::from_secs(30);
pub const GPU_START_ERROR: &str = "Could not start on the graphics card.";
pub const GPU_STOPPED_ERROR: &str = "Could not start on the graphics card.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    Gpu,
    Cpu,
}

pub struct LoadedModel {
    pub embedder: Arc<dyn Embedder>,
    pub device: Device,
    /// Short fixed reason (no paths) when GPU was attempted and fell back to CPU.
    pub gpu_error: Option<String>,
}

/// Args: configured `llama-server` path (if any), and whether GPU may be tried.
pub type Loader = Box<dyn Fn(Option<&Path>, bool) -> Result<LoadedModel, String> + Send + Sync>;

pub struct StoredVector {
    pub id: i64,
    pub source_id: String,
    pub vector: Vec<f32>,
}

#[derive(Default)]
struct Slot {
    embedder: Option<Arc<dyn Embedder>>,
    device: Option<Device>,
    vectors: Option<Arc<Vec<StoredVector>>>,
    last_used: Option<Instant>,
}

pub struct Engine {
    dir: PathBuf,
    loader: Loader,
    idle: Duration,
    slot: Mutex<Slot>,
    /// Optional `llama-server` path chosen by the user for GPU embeddings.
    gpu_server: Mutex<Option<PathBuf>>,
    /// Short fixed error from the last failed GPU start or mid-job crash (no paths).
    gpu_error: Mutex<Option<String>>,
    /// One model load at a time.
    load_gate: tokio::sync::Mutex<()>,
    watching: AtomicBool,
    /// Off while semantic search is switched off: the model is not (re)loaded.
    enabled: AtomicBool,
    /// When the model last failed to load, so searches don't retry every time.
    load_failed_at: Mutex<Option<Instant>>,
    /// Bumped when the vectors change, so a slow cache read can't store stale data.
    vectors_version: AtomicU64,
    /// Bumped to stop a running embedding job (a newer job, or search switched off).
    generation: AtomicU64,
}

/// Where the model files are: the bundled resources, or (in a dev build run
/// from the repo) the folder `npm run fetch-model` fills.
pub fn resolve_model_dir(resource_dir: Option<PathBuf>) -> PathBuf {
    let bundled = resource_dir.map(|d| d.join("models").join(MODEL_DIR));
    match bundled {
        Some(d) if has_model(&d) => d,
        _ if cfg!(debug_assertions) => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("models")
            .join(MODEL_DIR),
        Some(d) => d,
        None => PathBuf::from(MODEL_DIR),
    }
}

fn has_model(dir: &Path) -> bool {
    ["config.json", "tokenizer.json", "model.safetensors"]
        .iter()
        .all(|f| dir.join(f).is_file())
}

fn has_gguf(dir: &Path) -> bool {
    dir.join(GGUF_FILE).is_file()
}

impl Engine {
    pub fn new(dir: PathBuf, loader: Loader, idle: Duration) -> Arc<Self> {
        Arc::new(Self {
            dir,
            loader,
            idle,
            slot: Mutex::default(),
            gpu_server: Mutex::new(None),
            gpu_error: Mutex::new(None),
            load_gate: tokio::sync::Mutex::new(()),
            watching: AtomicBool::new(false),
            enabled: AtomicBool::new(true),
            load_failed_at: Mutex::new(None),
            vectors_version: AtomicU64::new(0),
            generation: AtomicU64::new(0),
        })
    }

    /// The real BGE model, read from `dir`. When a `llama-server` path is set
    /// and `model-f16.gguf` exists, tries the graphics card first and falls
    /// back to `BgeEmbedder` on any error.
    pub fn bge(dir: PathBuf) -> Arc<Self> {
        let d = dir.clone();
        Self::new(
            dir,
            Box::new(move |server, allow_gpu| {
                let mut gpu_error = None;
                if allow_gpu {
                    if let Some(bin) = server {
                        if has_gguf(&d) {
                            match LlamaEmbedder::start(bin, &d) {
                                Ok(e) => {
                                    return Ok(LoadedModel {
                                        embedder: Arc::new(e) as Arc<dyn Embedder>,
                                        device: Device::Gpu,
                                        gpu_error: None,
                                    });
                                }
                                Err(_) => {
                                    gpu_error = Some(GPU_START_ERROR.to_string());
                                }
                            }
                        }
                    }
                }
                BgeEmbedder::load(&d).map(|e| LoadedModel {
                    embedder: Arc::new(e) as Arc<dyn Embedder>,
                    device: Device::Cpu,
                    gpu_error,
                })
            }),
            IDLE_UNLOAD,
        )
    }

    pub fn model_present(&self) -> bool {
        has_model(&self.dir)
    }

    pub fn gguf_present(&self) -> bool {
        has_gguf(&self.dir)
    }

    pub fn gpu_server_set(&self) -> bool {
        self.gpu_server.lock().unwrap().is_some()
    }

    pub fn device(&self) -> Option<Device> {
        self.slot.lock().unwrap().device
    }

    pub fn gpu_error(&self) -> Option<String> {
        self.gpu_error.lock().unwrap().clone()
    }

    /// Change the configured `llama-server` path. If it changed, drops the
    /// currently loaded model so the next use picks up the new choice.
    pub fn set_gpu_server(&self, server: Option<PathBuf>) {
        let changed = {
            let mut cur = self.gpu_server.lock().unwrap();
            if *cur == server {
                false
            } else {
                *cur = server;
                true
            }
        };
        if changed {
            *self.gpu_error.lock().unwrap() = None;
            *self.load_failed_at.lock().unwrap() = None;
            self.unload();
        }
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.slot.lock().unwrap().embedder.is_some()
    }

    /// The loaded model, loading it first if needed. Marks it as just used.
    pub async fn embedder(self: &Arc<Self>) -> Result<Arc<dyn Embedder>, String> {
        self.embedder_with_device(true, true).await.map(|(e, _)| e)
    }

    /// The loaded model, loading it even when docs semantic search is switched off.
    pub async fn embedder_unchecked(self: &Arc<Self>) -> Result<Arc<dyn Embedder>, String> {
        self.embedder_with_device(true, false).await.map(|(e, _)| e)
    }

    async fn embedder_with_device(
        self: &Arc<Self>,
        allow_gpu: bool,
        require_enabled: bool,
    ) -> Result<(Arc<dyn Embedder>, Device), String> {
        const OFF: &str = "semantic search is off";
        if require_enabled && !self.enabled.load(Ordering::SeqCst) {
            return Err(OFF.into());
        }
        if let Some(hit) = self.touch_with_device(allow_gpu) {
            return Ok(hit);
        }
        let _gate = self.load_gate.lock().await;
        if let Some(hit) = self.touch_with_device(allow_gpu) {
            return Ok(hit);
        }
        if self
            .load_failed_at
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < LOAD_RETRY)
        {
            return Err("model unavailable".into());
        }
        let this = self.clone();
        let server = self.gpu_server.lock().unwrap().clone();
        let loaded =
            tokio::task::spawn_blocking(move || (this.loader)(server.as_deref(), allow_gpu))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
        let loaded = match loaded {
            Ok(m) => m,
            Err(e) => {
                *self.load_failed_at.lock().unwrap() = Some(Instant::now());
                return Err(e);
            }
        };
        *self.load_failed_at.lock().unwrap() = None;
        if allow_gpu || loaded.gpu_error.is_some() {
            *self.gpu_error.lock().unwrap() = loaded.gpu_error;
        }
        let device = loaded.device;
        let embedder = loaded.embedder;
        {
            // Checked under the slot lock: `set_enabled(false)` clears the slot
            // under the same lock, so a model that finished loading after the
            // switch-off is dropped here instead of lingering.
            let mut slot = self.slot.lock().unwrap();
            if require_enabled && !self.enabled.load(Ordering::SeqCst) {
                return Err(OFF.into());
            }
            slot.embedder = Some(embedder.clone());
            slot.device = Some(device);
            slot.last_used = Some(Instant::now());
        }
        if !self.watching.swap(true, Ordering::SeqCst) {
            tokio::spawn(self.clone().unload_when_idle());
        }
        Ok((embedder, device))
    }

    fn touch(&self) {
        let mut slot = self.slot.lock().unwrap();
        slot.last_used = Some(Instant::now());
    }

    fn touch_with_device(&self, allow_gpu: bool) -> Option<(Arc<dyn Embedder>, Device)> {
        let mut slot = self.slot.lock().unwrap();
        let (e, d) = (slot.embedder.clone()?, slot.device?);
        if !allow_gpu && d == Device::Gpu {
            return None;
        }
        slot.last_used = Some(Instant::now());
        Some((e, d))
    }

    async fn unload_when_idle(self: Arc<Self>) {
        let tick = (self.idle / 4).max(Duration::from_millis(10));
        loop {
            tokio::time::sleep(tick).await;
            let old = {
                let mut slot = self.slot.lock().unwrap();
                let idle = slot.last_used.is_none_or(|t| t.elapsed() >= self.idle);
                if idle {
                    self.watching.store(false, Ordering::SeqCst);
                    Some(std::mem::take(&mut *slot))
                } else {
                    None
                }
            };
            if let Some(old) = old {
                let _ = tokio::task::spawn_blocking(move || drop(old)).await;
                return;
            }
        }
    }

    /// Drop the model and the vector cache (they are rebuilt on next use).
    /// Drops the old slot outside the mutex so child shutdown never holds the lock.
    pub fn unload(&self) {
        let old = std::mem::take(&mut *self.slot.lock().unwrap());
        self.watching.store(false, Ordering::SeqCst);
        drop(old);
    }

    async fn unload_off_thread(&self) {
        let old = std::mem::take(&mut *self.slot.lock().unwrap());
        self.watching.store(false, Ordering::SeqCst);
        let _ = tokio::task::spawn_blocking(move || drop(old)).await;
    }

    /// Switch semantic search on or off. Off stops the running job and frees the
    /// model; it also stops a load that is still in progress from keeping it.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::SeqCst);
        if !on {
            self.cancel_embedding();
            self.unload();
        }
    }

    /// Stop any running embedding job.
    pub fn cancel_embedding(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn invalidate_vectors(&self) {
        self.vectors_version.fetch_add(1, Ordering::SeqCst);
        self.slot.lock().unwrap().vectors = None;
    }

    /// Whether any chunk has a vector (without loading them all).
    pub async fn has_vectors(&self, pool: &SqlitePool) -> bool {
        if let Some(v) = &self.slot.lock().unwrap().vectors {
            return !v.is_empty();
        }
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM doc_chunks WHERE embedding_model = ?1)")
            .bind(MODEL_NAME)
            .fetch_one(pool)
            .await
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub fn vectors_cached(&self) -> bool {
        self.slot.lock().unwrap().vectors.is_some()
    }

    /// All chunk vectors of the current model (cached while the model is loaded).
    pub async fn vectors(&self, pool: &SqlitePool) -> Result<Arc<Vec<StoredVector>>, sqlx::Error> {
        if let Some(v) = self.slot.lock().unwrap().vectors.clone() {
            return Ok(v);
        }
        let version = self.vectors_version.load(Ordering::SeqCst);
        let rows: Vec<(i64, String, Vec<u8>)> = sqlx::query_as(
            "SELECT id, source_id, embedding FROM doc_chunks
             WHERE embedding IS NOT NULL AND embedding_model = ?1",
        )
        .bind(MODEL_NAME)
        .fetch_all(pool)
        .await?;
        let all = Arc::new(
            rows.into_iter()
                .map(|(id, source_id, blob)| StoredVector {
                    id,
                    source_id,
                    vector: from_blob(&blob),
                })
                .collect::<Vec<_>>(),
        );
        if self.vectors_version.load(Ordering::SeqCst) == version {
            self.slot.lock().unwrap().vectors = Some(all.clone());
        }
        Ok(all)
    }

    /// Embed every chunk that has no vector for the current model, a few at a
    /// time, calling `progress(done, total)` after each batch. A newer job (or
    /// `cancel_embedding`) stops this one at the next batch (`superseded`). A
    /// chunk deleted meanwhile is simply not updated, so nothing is written for
    /// a removed source.
    pub async fn embed_pending(
        self: &Arc<Self>,
        pool: &SqlitePool,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<EmbedRun, String> {
        let job = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let result = self.embed_batches(pool, job, &mut progress).await;
        // The vectors changed. Dropping the search cache once per job (not per
        // batch) keeps searches during a long job from re-reading them all.
        self.invalidate_vectors();
        result.map(|embedded| EmbedRun {
            embedded,
            superseded: self.generation.load(Ordering::SeqCst) != job,
        })
    }

    async fn embed_batches(
        self: &Arc<Self>,
        pool: &SqlitePool,
        job: u64,
        progress: &mut impl FnMut(usize, usize),
    ) -> Result<usize, String> {
        let total: i64 = sqlx::query_scalar(PENDING_COUNT)
            .bind(MODEL_NAME)
            .fetch_one(pool)
            .await
            .map_err(|e| e.to_string())?;
        if total == 0 {
            return Ok(0);
        }
        let (mut embedder, mut device) = self.embedder_with_device(true, true).await?;
        let mut done = 0usize;
        while self.generation.load(Ordering::SeqCst) == job {
            let batch_size = if device == Device::Gpu {
                BATCH_GPU
            } else {
                BATCH_CPU
            };
            let rows: Vec<(i64, String, String, String)> = sqlx::query_as(PENDING_BATCH)
                .bind(MODEL_NAME)
                .bind(batch_size)
                .fetch_all(pool)
                .await
                .map_err(|e| e.to_string())?;
            if rows.is_empty() {
                break;
            }
            let texts: Arc<Vec<String>> = Arc::new(
                rows.iter()
                    .map(|(_, title, heading, content)| passage_text(title, heading, content))
                    .collect(),
            );
            let e = embedder.clone();
            let t = texts.clone();
            let first = tokio::task::spawn_blocking(move || e.embed(&t))
                .await
                .map_err(|e| e.to_string())?;
            let vectors = match first {
                Ok(v) => v,
                Err(_) if device == Device::Gpu => {
                    // Drop the failed GPU embedder, remember the reason, load CPU,
                    // and retry this exact batch once without losing rows.
                    drop(embedder);
                    self.unload_off_thread().await;
                    *self.gpu_error.lock().unwrap() = Some(GPU_STOPPED_ERROR.to_string());
                    let (cpu, cpu_device) = self.embedder_with_device(false, true).await?;
                    {
                        let mut err = self.gpu_error.lock().unwrap();
                        if err.is_none() {
                            *err = Some(GPU_STOPPED_ERROR.to_string());
                        }
                    }
                    embedder = cpu;
                    device = cpu_device;
                    let e = embedder.clone();
                    let t = texts.clone();
                    tokio::task::spawn_blocking(move || e.embed(&t))
                        .await
                        .map_err(|e| e.to_string())??
                }
                Err(e) => return Err(e),
            };
            self.touch();
            let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
            for ((id, ..), v) in rows.iter().zip(&vectors) {
                sqlx::query(
                    "UPDATE doc_chunks SET embedding = ?1, embedding_model = ?2 WHERE id = ?3",
                )
                .bind(to_blob(v))
                .bind(MODEL_NAME)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            }
            tx.commit().await.map_err(|e| e.to_string())?;
            done += rows.len();
            progress(done, total as usize);
        }
        Ok(done)
    }
}

/// How an embedding job ended.
#[derive(Debug)]
pub struct EmbedRun {
    #[cfg_attr(not(test), allow(dead_code))] // only the tests read the count
    pub embedded: usize,
    /// A newer job started, or semantic search was switched off, before it finished.
    pub superseded: bool,
}

const PENDING_COUNT: &str =
    "SELECT COUNT(*) FROM doc_chunks WHERE embedding IS NULL OR embedding_model IS NOT ?1";
const PENDING_BATCH: &str = "SELECT id, title, heading_path, content FROM doc_chunks
     WHERE embedding IS NULL OR embedding_model IS NOT ?1 ORDER BY id LIMIT ?2";

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::doc_search::index::{index_files, SourceFile};

    /// Two-dimensional "meaning": 1 = about time off, 0 = anything else.
    pub struct TopicEmbedder;

    impl Embedder for TopicEmbedder {
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            Ok(texts
                .iter()
                .map(|t| {
                    if t.contains("holiday") || t.contains("time away") {
                        vec![1.0, 0.0]
                    } else {
                        vec![0.0, 1.0]
                    }
                })
                .collect())
        }
    }

    pub fn topic_engine(idle: Duration) -> Arc<Engine> {
        Engine::new(
            PathBuf::new(),
            Box::new(|_, _| {
                Ok(LoadedModel {
                    embedder: Arc::new(TopicEmbedder) as Arc<dyn Embedder>,
                    device: Device::Cpu,
                    gpu_error: None,
                })
            }),
            idle,
        )
    }

    pub async fn pool_with_chunks() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, location, position, created_at)
             VALUES ('s', 'local', 'S', '/x', 0, 'now')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let files: Vec<SourceFile> = [
            (
                "leave.md",
                "# Leave\nStaff receive an annual holiday allowance.",
            ),
            ("deploy.md", "# Deploy\nThe pipeline runs on every merge."),
        ]
        .into_iter()
        .map(|(p, t)| SourceFile {
            path: p.into(),
            title: p.into(),
            text: t.into(),
            markdown: true,
        })
        .collect();
        index_files(&pool, "s", &files).await.unwrap();
        (dir, pool)
    }

    async fn embedded(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM doc_chunks WHERE embedding IS NOT NULL")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn embeds_pending_chunks_once_and_reports_progress() {
        let (_d, pool) = pool_with_chunks().await;
        let engine = topic_engine(IDLE_UNLOAD);
        let mut seen = vec![];
        let n = engine
            .embed_pending(&pool, |d, t| seen.push((d, t)))
            .await
            .unwrap();
        assert_eq!((n.embedded, embedded(&pool).await), (2, 2));
        assert!(!n.superseded);
        assert_eq!(seen, vec![(2, 2)]);
        // Nothing left to do the second time.
        assert_eq!(
            engine
                .embed_pending(&pool, |_, _| {})
                .await
                .unwrap()
                .embedded,
            0
        );
        // A vector from another model is stale and gets replaced.
        sqlx::query("UPDATE doc_chunks SET embedding_model = 'old' WHERE path = 'leave.md'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            engine
                .embed_pending(&pool, |_, _| {})
                .await
                .unwrap()
                .embedded,
            1
        );
    }

    #[tokio::test]
    async fn a_newer_job_stops_the_running_one() {
        let (_d, pool) = pool_with_chunks().await;
        let engine = topic_engine(IDLE_UNLOAD);
        let e = engine.clone();
        let n = engine
            .embed_pending(&pool, move |_, _| e.cancel_embedding())
            .await
            .unwrap();
        assert_eq!((n.embedded, n.superseded), (2, true)); // one batch holds both chunks
                                                           // With more chunks than one batch, the cancel stops it after the first.
        for i in 0..20 {
            sqlx::query(
                "INSERT INTO doc_chunks (source_id, path, title, heading_path, start_line, content)
                 VALUES ('s', 'm.md', 'm', '', ?1, 'filler')",
            )
            .bind(i)
            .execute(&pool)
            .await
            .unwrap();
        }
        let e = engine.clone();
        let n = engine
            .embed_pending(&pool, move |_, _| e.cancel_embedding())
            .await
            .unwrap();
        assert_eq!((n.embedded, n.superseded), (BATCH_CPU as usize, true));
    }

    #[tokio::test]
    async fn model_is_dropped_after_idling_and_reloaded_on_demand() {
        let engine = topic_engine(Duration::from_millis(40));
        engine.embedder().await.unwrap();
        assert!(engine.is_loaded());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!engine.is_loaded());
        engine.embedder().await.unwrap();
        assert!(engine.is_loaded());
    }

    #[tokio::test]
    async fn vectors_are_cached_until_invalidated() {
        let (_d, pool) = pool_with_chunks().await;
        let engine = topic_engine(IDLE_UNLOAD);
        engine.embed_pending(&pool, |_, _| {}).await.unwrap();
        let a = engine.vectors(&pool).await.unwrap();
        assert_eq!(a.len(), 2);
        assert!(Arc::ptr_eq(&a, &engine.vectors(&pool).await.unwrap()));
        engine.invalidate_vectors();
        assert!(!Arc::ptr_eq(&a, &engine.vectors(&pool).await.unwrap()));
    }

    #[tokio::test]
    async fn the_vector_cache_survives_batches_and_is_dropped_when_the_job_ends() {
        let (_d, pool) = pool_with_chunks().await;
        for i in 0..20 {
            sqlx::query(
                "INSERT INTO doc_chunks (source_id, path, title, heading_path, start_line, content)
                 VALUES ('s', 'm.md', 'm', '', ?1, 'filler')",
            )
            .bind(i)
            .execute(&pool)
            .await
            .unwrap();
        }
        let engine = topic_engine(IDLE_UNLOAD);
        engine.vectors(&pool).await.unwrap();
        assert!(engine.vectors_cached());
        let (e, mut batches) = (engine.clone(), 0);
        engine
            .embed_pending(&pool, |_, _| {
                batches += 1;
                assert!(e.vectors_cached(), "batch {batches} dropped the cache");
            })
            .await
            .unwrap();
        assert!(batches >= 2);
        assert!(!engine.vectors_cached());
    }

    #[tokio::test]
    async fn switching_off_while_the_model_loads_does_not_leave_it_loaded() {
        let engine = Engine::new(
            PathBuf::new(),
            Box::new(|_, _| {
                std::thread::sleep(Duration::from_millis(150));
                Ok(LoadedModel {
                    embedder: Arc::new(TopicEmbedder) as Arc<dyn Embedder>,
                    device: Device::Cpu,
                    gpu_error: None,
                })
            }),
            IDLE_UNLOAD,
        );
        let loading = tokio::spawn({
            let e = engine.clone();
            async move { e.embedder().await.map(|_| ()) }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        engine.set_enabled(false);
        assert!(loading.await.unwrap().is_err());
        assert!(!engine.is_loaded());
        assert!(engine.embedder().await.is_err()); // still off
        engine.set_enabled(true);
        assert!(engine.embedder().await.is_ok());
    }

    #[tokio::test]
    async fn a_failed_load_is_not_retried_on_every_search() {
        use std::sync::atomic::AtomicUsize;
        let (_d, pool) = pool_with_chunks().await;
        topic_engine(IDLE_UNLOAD)
            .embed_pending(&pool, |_, _| {})
            .await
            .unwrap(); // vectors are in the database
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let broken = Engine::new(
            PathBuf::new(),
            Box::new(move |_, _| {
                c.fetch_add(1, Ordering::SeqCst);
                Err("model file missing".into())
            }),
            IDLE_UNLOAD,
        );
        for _ in 0..3 {
            let r = crate::doc_search::search::search_hybrid(
                &pool,
                Some(&broken),
                "holiday",
                None,
                None,
                5,
            )
            .await
            .unwrap();
            assert_eq!(r.mode, crate::doc_search::search::SearchMode::Keyword);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Without a model the vectors are never read into memory.
        assert!(!broken.vectors_cached());
    }

    #[tokio::test]
    async fn prefers_gpu_and_falls_back_to_cpu_with_error() {
        let engine = Engine::new(
            PathBuf::new(),
            Box::new(|server, allow_gpu| {
                if allow_gpu && server.is_some_and(|p| p.ends_with("good")) {
                    return Ok(LoadedModel {
                        embedder: Arc::new(TopicEmbedder),
                        device: Device::Gpu,
                        gpu_error: None,
                    });
                }
                let gpu_error =
                    (allow_gpu && server.is_some()).then(|| GPU_START_ERROR.to_string());
                Ok(LoadedModel {
                    embedder: Arc::new(TopicEmbedder),
                    device: Device::Cpu,
                    gpu_error,
                })
            }),
            IDLE_UNLOAD,
        );

        engine.set_gpu_server(Some(PathBuf::from("/bin/good")));
        engine.embedder().await.unwrap();
        assert_eq!(engine.device(), Some(Device::Gpu));
        assert_eq!(engine.gpu_error(), None);

        // Changing to a broken server drops the loaded model and falls back to CPU.
        engine.set_gpu_server(Some(PathBuf::from("/bin/bad")));
        assert!(!engine.is_loaded());
        assert_eq!(engine.device(), None);
        engine.embedder().await.unwrap();
        assert_eq!(engine.device(), Some(Device::Cpu));
        assert_eq!(engine.gpu_error().as_deref(), Some(GPU_START_ERROR));
    }

    #[tokio::test]
    async fn mid_job_gpu_failure_continues_same_batch_on_cpu_without_losing_rows() {
        use std::sync::atomic::AtomicUsize;

        struct FailingGpu {
            calls: AtomicUsize,
            seen: Arc<Mutex<Vec<usize>>>,
            dropped: Arc<AtomicBool>,
        }
        impl Drop for FailingGpu {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::SeqCst);
            }
        }
        impl Embedder for FailingGpu {
            fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
                self.seen.lock().unwrap().push(texts.len());
                if self.calls.fetch_add(1, Ordering::SeqCst) == 1 {
                    return Err("gpu crashed".into());
                }
                Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
            }
        }

        let (_d, pool) = pool_with_chunks().await;
        for i in 0..68 {
            sqlx::query(
                "INSERT INTO doc_chunks (source_id, path, title, heading_path, start_line, content)
                 VALUES ('s', 'm.md', 'm', '', ?1, 'filler')",
            )
            .bind(i)
            .execute(&pool)
            .await
            .unwrap();
        }
        // Total pending = 70: batch 1 takes 64 on GPU, batch 2 takes 6, fails, retries on CPU.
        let gpu_dropped = Arc::new(AtomicBool::new(false));
        let seen_batches = Arc::new(Mutex::new(Vec::<usize>::new()));
        let dropped_flag = gpu_dropped.clone();
        let batches_ref = seen_batches.clone();
        let cpu_loads = Arc::new(AtomicUsize::new(0));
        let cpu_loads_ref = cpu_loads.clone();

        let engine = Engine::new(
            PathBuf::new(),
            Box::new(move |server, allow_gpu| {
                if allow_gpu && server.is_some() {
                    return Ok(LoadedModel {
                        embedder: Arc::new(FailingGpu {
                            calls: AtomicUsize::new(0),
                            seen: batches_ref.clone(),
                            dropped: dropped_flag.clone(),
                        }),
                        device: Device::Gpu,
                        gpu_error: None,
                    });
                }
                cpu_loads_ref.fetch_add(1, Ordering::SeqCst);
                Ok(LoadedModel {
                    embedder: Arc::new(TopicEmbedder),
                    device: Device::Cpu,
                    gpu_error: None,
                })
            }),
            IDLE_UNLOAD,
        );
        engine.set_gpu_server(Some(PathBuf::from("/bin/llama-server")));

        let run = engine.embed_pending(&pool, |_, _| {}).await.unwrap();
        assert_eq!(run.embedded, 70);
        assert_eq!(embedded(&pool).await, 70);
        assert_eq!(*seen_batches.lock().unwrap(), vec![64, 6]);
        assert!(gpu_dropped.load(Ordering::SeqCst));
        assert_eq!(cpu_loads.load(Ordering::SeqCst), 1);
        assert_eq!(engine.device(), Some(Device::Cpu));
        assert_eq!(engine.gpu_error().as_deref(), Some(GPU_STOPPED_ERROR));
    }

    #[tokio::test]
    async fn changing_gpu_server_path_reloads_model() {
        use std::sync::atomic::AtomicUsize;

        let calls = Arc::new(Mutex::new(Vec::<Option<PathBuf>>::new()));
        let calls_ref = calls.clone();
        let loads = Arc::new(AtomicUsize::new(0));
        let loads_ref = loads.clone();
        let engine = Engine::new(
            PathBuf::new(),
            Box::new(move |server, _| {
                calls_ref
                    .lock()
                    .unwrap()
                    .push(server.map(Path::to_path_buf));
                loads_ref.fetch_add(1, Ordering::SeqCst);
                Ok(LoadedModel {
                    embedder: Arc::new(TopicEmbedder),
                    device: if server.is_some() {
                        Device::Gpu
                    } else {
                        Device::Cpu
                    },
                    gpu_error: None,
                })
            }),
            IDLE_UNLOAD,
        );

        engine.embedder().await.unwrap();
        // Same path is a no-op (stays loaded).
        engine.set_gpu_server(None);
        assert!(engine.is_loaded());

        engine.set_gpu_server(Some(PathBuf::from("/one/llama-server")));
        assert!(!engine.is_loaded());
        engine.embedder().await.unwrap();

        engine.set_gpu_server(Some(PathBuf::from("/two/llama-server")));
        assert!(!engine.is_loaded());
        engine.embedder().await.unwrap();

        assert_eq!(loads.load(Ordering::SeqCst), 3);
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                None,
                Some(PathBuf::from("/one/llama-server")),
                Some(PathBuf::from("/two/llama-server")),
            ]
        );
    }

    /// Needs the real model (`npm run fetch-model`):
    /// `cargo test --release real_model_end_to_end -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_model_end_to_end() {
        use crate::doc_search::search::search_hybrid;
        let (_d, pool) = pool_with_chunks().await; // two tiny docs, replaced below
        sqlx::query("DELETE FROM doc_chunks")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM doc_indexed_files")
            .execute(&pool)
            .await
            .unwrap();
        let docs = [
            ("leave.md", "# Time off\n## Annual leave\nEvery employee gets twenty paid days of vacation per year. Requests go to your manager at least two weeks ahead."),
            ("deploy.md", "# Releases\n## Deploying\nThe pipeline builds and ships to production on every merge to main. Rollbacks are one click in the dashboard."),
            ("expenses.md", "# Expenses\n## Reimbursement\nSubmit receipts within thirty days. Meals while travelling are covered up to fifty dollars a day."),
            ("oncall.md", "# On-call\n## Rotation\nEngineers take the pager one week in six. Handover happens Monday at ten."),
        ];
        let files: Vec<SourceFile> = docs
            .iter()
            .map(|(p, t)| SourceFile {
                path: p.to_string(),
                title: p.to_string(),
                text: t.to_string(),
                markdown: true,
            })
            .collect();
        index_files(&pool, "s", &files).await.unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("models")
            .join("bge-base-en-v1.5");
        let engine = Engine::bge(dir);
        let t = Instant::now();
        engine.embed_pending(&pool, |_, _| {}).await.unwrap();
        println!("embedded 4 docs (incl. model load) in {:?}", t.elapsed());
        for (q, want) in [
            ("how much holiday do I get", "leave.md"),
            ("undo a bad release", "deploy.md"),
            (
                "can I claim back my lunch on a business trip",
                "expenses.md",
            ),
            ("who is carrying the pager", "oncall.md"),
        ] {
            let t = Instant::now();
            let r = search_hybrid(&pool, Some(&engine), q, None, None, 5)
                .await
                .unwrap();
            println!(
                "{q:?} -> {:?} in {:?}",
                r.hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(),
                t.elapsed()
            );
            assert_eq!(r.hits[0].path, want, "{q}");
        }
    }
}
