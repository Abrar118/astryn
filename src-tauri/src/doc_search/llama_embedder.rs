//! Graphics-card text embeddings via a private, temporary `llama-server`
//! process running the GGUF copy of BGE-base-en-v1.5 (`model-f16.gguf`).
//!
//! Astryn never talks to the user's llama.cpp router or any chat model here:
//! it spawns its own loopback-only server with a fresh random API key, uses it
//! while embeddings are needed, and kills and reaps it on drop (idle unload,
//! path change, failure fallback, or app exit).
//!
//! Note: `windows-sys` / `windows` are not direct crate dependencies in
//! `Cargo.toml`, so this module relies on `Drop` (kill + wait) and the app
//! exit hook rather than a Windows Job Object.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::header::AUTHORIZATION;
use reqwest::redirect::Policy;
use reqwest::Client;
use serde_json::{json, Value};
use tokenizers::Tokenizer;

use super::embedder::{l2_normalize, load_tokenizer, Embedder};
use crate::assistant::sessions::child_env;

pub const GGUF_FILE: &str = "model-f16.gguf";
pub const EMBEDDING_DIM: usize = 768;
const MAX_BATCH: usize = 32;
const MAX_REQ_TOKENS: usize = 16_000;
const HEALTH_POLL: Duration = Duration::from_millis(100);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(20);
const HEALTH_REQ_TIMEOUT: Duration = Duration::from_secs(2);
const EMBED_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const TRIAL_NORM_TOLERANCE: f32 = 0.05;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Owns the spawned `llama-server` child and ensures it is killed and reaped on
/// any early return in `start()` as well as when `LlamaEmbedder` is dropped.
struct ServerProcess {
    child: Child,
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct LlamaEmbedder {
    process: ServerProcess,
    rt: Mutex<tokio::runtime::Runtime>,
    http: Client,
    base_url: String,
    api_key: String,
    tokenizer: Tokenizer,
}

/// Bind `127.0.0.1:0`, read the assigned port, and drop the listener.
fn free_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("port: {e}"))?
        .port();
    Ok(port)
}

/// Split token-id sequences into contiguous batches of at most `MAX_BATCH`
/// items and at most `MAX_REQ_TOKENS` tokens combined.
fn split_batches(encoded: &[Vec<u32>]) -> Vec<&[Vec<u32>]> {
    let mut batches = Vec::new();
    let mut start = 0usize;
    let mut tokens = 0usize;
    for (i, ids) in encoded.iter().enumerate() {
        let count = i - start;
        if count > 0 && (count >= MAX_BATCH || tokens + ids.len() > MAX_REQ_TOKENS) {
            batches.push(&encoded[start..i]);
            start = i;
            tokens = 0;
        }
        tokens += ids.len();
    }
    if start < encoded.len() {
        batches.push(&encoded[start..]);
    }
    batches
}

/// Parse an OpenAI-compatible `/v1/embeddings` response, sort by `index`, and
/// verify count, index uniqueness/coverage, dimension, and finiteness.
fn parse_embeddings(v: &Value, expected: usize) -> Result<Vec<Vec<f32>>, String> {
    let items = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing data array".to_string())?;
    if items.len() != expected {
        return Err(format!(
            "expected {expected} embeddings, got {}",
            items.len()
        ));
    }
    let mut indexed = Vec::with_capacity(expected);
    for item in items {
        let idx = item
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing embedding index".to_string())?;
        let idx = usize::try_from(idx).map_err(|_| "invalid embedding index".to_string())?;
        let raw = item
            .get("embedding")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing embedding vector".to_string())?;
        if raw.len() != EMBEDDING_DIM {
            return Err(format!("expected {EMBEDDING_DIM} dims, got {}", raw.len()));
        }
        let mut vec = Vec::with_capacity(EMBEDDING_DIM);
        for num in raw {
            let x = num
                .as_f64()
                .map(|f| f as f32)
                .ok_or_else(|| "non-numeric embedding value".to_string())?;
            if !x.is_finite() {
                return Err("non-finite embedding value".to_string());
            }
            vec.push(x);
        }
        indexed.push((idx, vec));
    }
    indexed.sort_by_key(|(idx, _)| *idx);
    for (expected_idx, (idx, _)) in indexed.iter().enumerate() {
        if *idx != expected_idx {
            return Err("embedding indices are not contiguous".to_string());
        }
    }
    Ok(indexed.into_iter().map(|(_, vec)| vec).collect())
}

fn vector_norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        // The runtime only runs during a request, so it can't see the server close
        // an idle connection; reusing one after a pause would fail.
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|e| format!("http client: {e}"))
}

impl LlamaEmbedder {
    /// Start a private `llama-server` for `model_dir/model-f16.gguf`, wait for
    /// `/health`, and confirm it answers with one valid 768-dim unit vector.
    pub fn start(server: &Path, model_dir: &Path) -> Result<Self, String> {
        if !server.is_absolute() || !server.is_file() {
            return Err("server binary unavailable".to_string());
        }
        let model_path = model_dir.join(GGUF_FILE);
        if !model_path.is_file() {
            return Err("gguf model missing".to_string());
        }
        let tokenizer = load_tokenizer(model_dir, false)?;
        let port = free_loopback_port()?;
        let api_key = crate::phone::store::new_token()
            .ok_or_else(|| "could not generate api key".to_string())?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|e| format!("runtime: {e}"))?;
        let http = build_http_client()?;

        let mut cmd = Command::new(server);
        cmd.arg("-m")
            .arg(&model_path)
            .args([
                "--embedding",
                "--pooling",
                "cls",
                "-ngl",
                "99",
                "-c",
                "16384",
                "-b",
                "4096",
                "-ub",
                "4096",
                "-np",
                "32",
                "--host",
                "127.0.0.1",
                "--port",
            ])
            .arg(port.to_string())
            .env_clear()
            .envs(child_env(std::env::vars_os()))
            .env("LLAMA_API_KEY", &api_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let child = cmd
            .spawn()
            .map_err(|_| "could not start llama-server".to_string())?;

        let mut embedder = Self {
            process: ServerProcess { child },
            rt: Mutex::new(rt),
            http,
            base_url: format!("http://127.0.0.1:{port}"),
            api_key,
            tokenizer,
        };
        embedder.wait_until_healthy()?;
        embedder.warm_up()?;
        Ok(embedder)
    }

    fn wait_until_healthy(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + HEALTH_TIMEOUT;
        let url = format!("{}/health", self.base_url);
        loop {
            if let Some(status) = self
                .process
                .child
                .try_wait()
                .map_err(|_| "server status check failed".to_string())?
            {
                return Err(format!("llama-server exited early ({status})"));
            }
            let ready = {
                let rt = self.rt.lock().unwrap();
                rt.block_on(async {
                    self.http
                        .get(&url)
                        .timeout(HEALTH_REQ_TIMEOUT)
                        .send()
                        .await
                        .ok()
                        .is_some_and(|r| r.status().is_success())
                })
            };
            if ready {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("llama-server did not become ready in time".to_string());
            }
            std::thread::sleep(HEALTH_POLL);
        }
    }

    fn warm_up(&self) -> Result<(), String> {
        let mut vecs = self.embed_raw(&["warm up".to_string()])?;
        let v = vecs
            .pop()
            .ok_or_else(|| "empty trial embedding".to_string())?;
        if v.len() != EMBEDDING_DIM || !v.iter().all(|x| x.is_finite()) {
            return Err("invalid trial embedding".to_string());
        }
        let norm = vector_norm(&v);
        if !norm.is_finite() || (norm - 1.0).abs() > TRIAL_NORM_TOLERANCE {
            return Err("unexpected trial embedding norm".to_string());
        }
        Ok(())
    }

    fn encode_texts(&self, texts: &[String]) -> Result<Vec<Vec<u32>>, String> {
        let encoded = self
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| e.to_string())?;
        Ok(encoded.into_iter().map(|e| e.get_ids().to_vec()).collect())
    }

    fn embed_raw(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let encoded = self.encode_texts(texts)?;
        let batches = split_batches(&encoded);
        let url = format!("{}/v1/embeddings", self.base_url);
        let auth = format!("Bearer {}", self.api_key);
        let mut out = Vec::with_capacity(encoded.len());

        let rt = self.rt.lock().unwrap();
        for batch in batches {
            let body = json!({
                "model": "bge",
                "input": batch,
            });
            let value: Value = rt.block_on(async {
                let resp = self
                    .http
                    .post(&url)
                    .header(AUTHORIZATION, &auth)
                    .timeout(EMBED_TIMEOUT)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|_| "embedding request failed".to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("embedding request HTTP {}", resp.status()));
                }
                resp.json::<Value>()
                    .await
                    .map_err(|_| "invalid embedding response".to_string())
            })?;
            out.extend(parse_embeddings(&value, batch.len())?);
        }
        Ok(out)
    }
}

impl Embedder for LlamaEmbedder {
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let mut vectors = self.embed_raw(texts)?;
        for v in &mut vectors {
            l2_normalize(v);
        }
        Ok(vectors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_after_a_pause_opens_a_new_connection() {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        // Answers once per connection and then goes quiet, keeping it open: a
        // client that reuses the connection never gets a second answer.
        let server = std::thread::spawn(move || {
            let mut open = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .unwrap();
                open.push(s);
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = build_http_client().unwrap();
        for _ in 0..2 {
            let send = http
                .post(&url)
                .body("x")
                .timeout(Duration::from_secs(3))
                .send();
            rt.block_on(async { send.await.unwrap().text().await.unwrap() });
            std::thread::sleep(Duration::from_millis(100));
        }
        server.join().unwrap();
    }

    #[test]
    fn split_batches_enforces_count_and_token_limits() {
        // 32 items of 512 tokens = 16,384 > 16,000, so the token cap splits first.
        let long: Vec<Vec<u32>> = (0..33).map(|_| vec![1u32; 512]).collect();
        let batches = split_batches(&long);
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].len(), 31); // 31 * 512 = 15,872 <= 16,000
        assert_eq!(batches[1].len(), 2);

        // Short items hit the 32-item batch cap.
        let short: Vec<Vec<u32>> = (0..70).map(|_| vec![1u32; 10]).collect();
        let batches = split_batches(&short);
        assert_eq!(
            batches.iter().map(|b| b.len()).collect::<Vec<_>>(),
            vec![32, 32, 6]
        );
    }

    #[test]
    fn parse_embeddings_sorts_by_index_and_checks_shape() {
        let mut v0 = vec![0.0; EMBEDDING_DIM];
        v0[0] = 1.0;
        let mut v1 = vec![0.0; EMBEDDING_DIM];
        v1[1] = 1.0;
        let payload = json!({
            "data": [
                { "index": 1, "embedding": v1 },
                { "index": 0, "embedding": v0 },
            ]
        });
        let out = parse_embeddings(&payload, 2).unwrap();
        assert_eq!(out[0][0], 1.0);
        assert_eq!(out[1][1], 1.0);

        assert!(parse_embeddings(&payload, 1).is_err());
        let bad_dim = json!({ "data": [{ "index": 0, "embedding": [1.0, 2.0] }] });
        assert!(parse_embeddings(&bad_dim, 1).is_err());
        let dup_idx = json!({
            "data": [
                { "index": 0, "embedding": v0 },
                { "index": 0, "embedding": v1 },
            ]
        });
        assert!(parse_embeddings(&dup_idx, 2).is_err());
    }

    /// Needs the real model (`npm run fetch-model`) and `ASTRYN_LLAMA_SERVER`:
    /// `cargo test --manifest-path src-tauri/Cargo.toml llama_matches_bge -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn llama_matches_bge() {
        use crate::doc_search::embedder::{BgeEmbedder, MODEL_DIR};

        let server = std::path::PathBuf::from(
            std::env::var("ASTRYN_LLAMA_SERVER").expect("set ASTRYN_LLAMA_SERVER to llama-server"),
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("models")
            .join(MODEL_DIR);
        let cpu = BgeEmbedder::load(&dir).unwrap();
        let gpu = LlamaEmbedder::start(&server, &dir).unwrap();

        let mut texts: Vec<String> = (0..35)
            .map(|i| {
                format!("Document {i}: annual leave policy and deployment steps for team {i}.")
            })
            .collect();
        // Five passages deliberately longer than 512 tokens to verify truncation parity.
        for i in 0..5 {
            texts.push(format!(
                "Long doc {i}: {}",
                "architecture design review notes ".repeat(220)
            ));
        }
        assert_eq!(texts.len(), 40);

        let a = cpu.embed(&texts).unwrap();
        let b = gpu.embed(&texts).unwrap();
        for (i, (va, vb)) in a.iter().zip(&b).enumerate() {
            let cosine: f32 = va.iter().zip(vb).map(|(x, y)| x * y).sum();
            assert!(cosine >= 0.999, "text {i}: cosine={cosine}");
        }
    }
}
