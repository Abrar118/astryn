//! The optional on-device report model: Qwen2.5-1.5B-Instruct, GGUF Q4_K_M
//! (Apache-2.0), downloaded on request into the app data dir.
//!
//! It exists in memory only while a report is being written: loaded when
//! generation starts, dropped as soon as it finishes or is cancelled.

pub mod download;
pub mod qwen;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use download::FileSpec;

use crate::generators::llm::LlmError;

/// Shown in Settings and the Reports header, and stored as the model name.
pub const MODEL_ID: &str = "qwen2.5-1.5b-instruct-q4_k_m";
/// Folder under `<app data>/models/`.
pub const MODEL_DIR: &str = "qwen2.5-1.5b-instruct-q4_k_m";
pub const TOKENIZER_FILE: &str = "tokenizer.json";
pub const GGUF_FILE: &str = "qwen2.5-1.5b-instruct-q4_k_m.gguf";

/// Pinned: the upstream revision (commit) and the SHA-256 of each file, from
/// the Hugging Face file metadata. The GGUF repo ships no tokenizer, so that
/// comes from the base model repo.
pub const FILES: [FileSpec<'static>; 2] = [
    FileSpec {
        name: TOKENIZER_FILE,
        url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct/resolve/989aa7980e4cf806f80c7fef2b1adb7bc71aa306/tokenizer.json",
        sha256: "c0382117ea329cdf097041132f6d735924b697924d6f6fc3945713e96ce87539",
        size: 7_031_645,
    },
    FileSpec {
        name: GGUF_FILE,
        url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/91cad51170dc346986eccefdc2dd33a9da36ead9/qwen2.5-1.5b-instruct-q4_k_m.gguf",
        sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
        size: 1_117_320_736,
    },
];

pub fn total_bytes() -> u64 {
    FILES.iter().map(|f| f.size).sum()
}

/// A loaded model. Blocking; call from a worker thread.
pub trait ChatModel: Send {
    /// Stream the reply to `prompt` (already templated) through `on_token`.
    /// `keep_going` is polled between tokens; false ends it with `Canceled`.
    fn generate(
        &mut self,
        prompt: &str,
        keep_going: &mut (dyn FnMut() -> bool + Send),
        on_token: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), LlmError>;
}

pub type Loader = Box<dyn Fn(&Path) -> Result<Box<dyn ChatModel>, String> + Send + Sync>;

pub struct LocalLlm {
    dir: PathBuf,
    loader: Loader,
    /// One generation at a time (a newer report waits for the older one to stop).
    gate: tokio::sync::Mutex<()>,
    /// True only while the model is in memory.
    loaded: AtomicBool,
    pub downloading: AtomicBool,
    pub cancel_download: AtomicBool,
}

/// Marks the model as in memory; clears the mark when dropped (also on panic).
struct LoadedMark<'a>(&'a AtomicBool);

impl<'a> LoadedMark<'a> {
    fn set(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag)
    }
}

impl Drop for LoadedMark<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl LocalLlm {
    pub fn new(dir: PathBuf, loader: Loader) -> Arc<Self> {
        Arc::new(Self {
            dir,
            loader,
            gate: tokio::sync::Mutex::new(()),
            loaded: AtomicBool::new(false),
            downloading: AtomicBool::new(false),
            cancel_download: AtomicBool::new(false),
        })
    }

    /// The real Qwen model, read from `<models_root>/MODEL_DIR`.
    pub fn qwen(models_root: &Path) -> Arc<Self> {
        Self::new(
            models_root.join(MODEL_DIR),
            Box::new(|dir| qwen::QwenModel::load(dir).map(|m| Box::new(m) as Box<dyn ChatModel>)),
        )
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn model_present(&self) -> bool {
        FILES.iter().all(|f| download::is_present(&self.dir, f))
    }

    /// Bytes of an interrupted download that a retry would resume from.
    pub fn partial_bytes(&self) -> u64 {
        FILES
            .iter()
            .map(|f| {
                if download::is_present(&self.dir, f) {
                    f.size
                } else {
                    download::partial_bytes(&self.dir, f)
                }
            })
            .sum()
    }

    #[cfg(test)]
    pub fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    /// Delete the model files and any partial download.
    pub fn remove_files(&self) -> std::io::Result<()> {
        match std::fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Write the reply to `system`/`user`. The model is loaded for the call and
    /// dropped as soon as it ends — finished, failed or cancelled.
    pub async fn generate(
        self: &Arc<Self>,
        system: String,
        user: String,
        keep_going: impl Fn() -> bool + Send + Sync + 'static,
        on_token: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<String, LlmError> {
        let _gate = self.gate.lock().await;
        if !keep_going() {
            return Err(LlmError::Canceled);
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            this.generate_blocking(&system, &user, &keep_going, &on_token)
        })
        .await
        .map_err(|_| LlmError::LocalModel)?
    }

    fn generate_blocking(
        &self,
        system: &str,
        user: &str,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        on_token: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<String, LlmError> {
        let mut model = (self.loader)(&self.dir).map_err(|_| LlmError::LocalModel)?;
        let _mark = LoadedMark::set(&self.loaded);
        let mut text = String::new();
        let result = model.generate(
            &qwen::chatml_prompt(system, user),
            &mut || keep_going(),
            &mut |t| {
                text.push_str(t);
                on_token(t);
            },
        );
        // Free the weights before the mark clears.
        drop(model);
        result?;
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(LlmError::Malformed);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Streams fixed tokens; records how many models are alive.
    struct Fake {
        alive: Arc<AtomicUsize>,
        tokens: Vec<&'static str>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.alive.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl ChatModel for Fake {
        fn generate(
            &mut self,
            prompt: &str,
            keep_going: &mut (dyn FnMut() -> bool + Send),
            on_token: &mut (dyn FnMut(&str) + Send),
        ) -> Result<(), LlmError> {
            assert!(prompt.starts_with("<|im_start|>system\n"));
            for t in &self.tokens {
                if !keep_going() {
                    return Err(LlmError::Canceled);
                }
                on_token(t);
            }
            Ok(())
        }
    }

    fn fake(alive: &Arc<AtomicUsize>) -> Arc<LocalLlm> {
        let alive = alive.clone();
        LocalLlm::new(
            PathBuf::from("unused"),
            Box::new(move |_| {
                alive.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Fake {
                    alive: alive.clone(),
                    tokens: vec!["Done ", "AST-1"],
                }) as Box<dyn ChatModel>)
            }),
        )
    }

    #[tokio::test]
    async fn the_model_is_only_in_memory_while_generating() {
        let alive = Arc::new(AtomicUsize::new(0));
        let llm = fake(&alive);
        assert!(!llm.is_loaded());

        let seen_loaded = Arc::new(AtomicBool::new(false));
        let (l2, s2) = (llm.clone(), seen_loaded.clone());
        let text = llm
            .generate(
                "sys".into(),
                "user".into(),
                || true,
                move |_| s2.store(l2.is_loaded(), Ordering::SeqCst),
            )
            .await
            .unwrap();

        assert_eq!(text, "Done AST-1");
        assert!(seen_loaded.load(Ordering::SeqCst), "loaded while streaming");
        assert!(!llm.is_loaded(), "unloaded once the report is done");
        assert_eq!(alive.load(Ordering::SeqCst), 0, "weights dropped");
    }

    #[tokio::test]
    async fn cancelling_unloads_too_and_a_failed_load_never_marks_loaded() {
        let alive = Arc::new(AtomicUsize::new(0));
        let llm = fake(&alive);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let r = llm
            .generate(
                "s".into(),
                "u".into(),
                move || c.fetch_add(1, Ordering::SeqCst) < 2, // true for the gate + first token only
                |_| {},
            )
            .await;
        assert_eq!(r, Err(LlmError::Canceled));
        assert!(!llm.is_loaded());
        assert_eq!(alive.load(Ordering::SeqCst), 0);

        let broken = LocalLlm::new(PathBuf::new(), Box::new(|_| Err("no file".into())));
        let r = broken
            .generate("s".into(), "u".into(), || true, |_| {})
            .await;
        assert_eq!(r, Err(LlmError::LocalModel));
        assert!(!broken.is_loaded());
    }

    #[test]
    fn pinned_hashes_are_well_formed() {
        for f in &FILES {
            assert_eq!(f.sha256.len(), 64, "{}", f.name);
            assert!(f.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(f.url.starts_with("https://huggingface.co/"));
        }
    }
}
