//! Manages the local `llama-server` router process for the assistant and reports.
//!
//! Astryn spawns `llama-server` inside a [`ChildJob`] (Windows Job Object with
//! `KILL_ON_JOB_CLOSE`, or a Unix process group) so it and every model child it
//! starts end when Astryn stops it or closes. An API key is passed only through
//! the `LLAMA_API_KEY` environment variable, never in arguments, logs, or errors.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use regex::Regex;
use reqwest::Url;
use serde::Serialize;
use sqlx::SqlitePool;

use super::engine;
use super::router::{is_active, ModelState, Router, RouterError};
use crate::assistant::sessions::child_env;
use crate::child_job::ChildJob;
use crate::commands::reports::{
    get_llm_config_logic, set_llm_config_logic, LLAMACPP_PROVIDER, LLM_BASE_URL_KEY,
    LLM_PROVIDER_KEY,
};
use crate::commands::{AppState, LLM_API_KEY_ACCOUNT};
use crate::db;

pub const LLAMA_SERVER_PATH_KEY: &str = "llama_server_path";
pub const LLAMA_MODELS_KEY: &str = "llama_models";
pub const LLAMA_AUTOSTART_KEY: &str = "llama_autostart";
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8080";
pub const MODEL_SERVER_CHANGED_EVENT: &str = "model-server-changed";
pub const WRONG_KEY_MSG: &str = "Another program uses this address, or the key is different.";
pub const BUSY_MSG: &str = "The assistant is writing. Stop it first or wait.";

const STDERR_TAIL_CAP: usize = 4096;
const STDERR_LINE_MAX_CHARS: usize = 200;
const STDERR_DRAIN_WAIT: Duration = Duration::from_millis(100);
const UNLOAD_POLL_CHECKS: usize = 10;
const UNLOAD_POLL_DELAY: Duration = Duration::from_millis(150);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelsKind {
    Preset,
    Dir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerRunState {
    Off,
    Starting,
    Running,
    Outside,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerModel {
    pub id: String,
    pub state: ModelState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelServerStatus {
    pub program_set: bool,
    pub models_set: bool,
    pub models_name: Option<String>,
    pub state: ServerRunState,
    pub error: Option<String>,
    pub autostart: bool,
    pub models: Vec<ServerModel>,
    pub assistant_model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub api_key: String,
}

pub trait RunningServer: Send + 'static {
    /// Returns `Some(status)` if the process has exited, else `None`.
    fn check_exited(&mut self) -> Option<String>;
    /// Last non-empty line from stderr (up to 200 chars, paths and key removed).
    fn last_stderr_line(&self) -> Option<String>;
    /// Stop the process and all its children, waiting at most `timeout`.
    fn stop(&mut self, timeout: Duration);
}

pub trait ServerSpawner: Send + Sync {
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn RunningServer>, String>;
}

#[derive(Debug, Clone, Copy)]
pub struct ServerTiming {
    pub start_timeout: Duration,
    pub stop_timeout: Duration,
    pub poll_interval: Duration,
    pub failure_cooldown: Duration,
}

impl Default for ServerTiming {
    fn default() -> Self {
        Self {
            start_timeout: Duration::from_secs(60),
            stop_timeout: Duration::from_secs(10),
            poll_interval: Duration::from_millis(200),
            failure_cooldown: Duration::from_secs(60),
        }
    }
}

struct SystemServer {
    job: ChildJob,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    api_key: String,
}

impl SystemServer {
    fn drain_wait(&mut self) {
        if let Some(ref handle) = self.stderr_thread {
            let deadline = Instant::now() + STDERR_DRAIN_WAIT;
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if self
            .stderr_thread
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            if let Some(handle) = self.stderr_thread.take() {
                let _ = handle.join();
            }
        }
    }
}

impl RunningServer for SystemServer {
    fn check_exited(&mut self) -> Option<String> {
        match self.job.try_wait() {
            Ok(Some(status)) => {
                self.drain_wait();
                Some(status.to_string())
            }
            Ok(None) => None,
            Err(_) => Some("unknown status".to_string()),
        }
    }

    fn last_stderr_line(&self) -> Option<String> {
        let bytes = self
            .stderr_tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        sanitize_stderr_line(&bytes, &self.api_key)
    }

    fn stop(&mut self, timeout: Duration) {
        self.job.terminate_and_wait(timeout);
        self.drain_wait();
    }
}

#[derive(Default)]
struct SystemSpawner;

impl ServerSpawner for SystemSpawner {
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn RunningServer>, String> {
        use std::io::Read;

        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(child_env(std::env::vars_os()))
            .env("LLAMA_API_KEY", &spec.api_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut job =
            ChildJob::spawn(cmd).map_err(|_| "Could not start llama-server.".to_string())?;
        let stderr_tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_thread = job.take_stderr().and_then(|mut stderr| {
            let tail_ref = stderr_tail.clone();
            std::thread::Builder::new()
                .name("llama-server-stderr".to_string())
                .spawn(move || {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = stderr.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let mut tail = tail_ref.lock().unwrap_or_else(|e| e.into_inner());
                        tail.extend_from_slice(&buf[..n]);
                        if tail.len() > STDERR_TAIL_CAP {
                            let excess = tail.len() - STDERR_TAIL_CAP;
                            tail.drain(..excess);
                        }
                    }
                })
                .ok()
        });

        Ok(Box::new(SystemServer {
            job,
            stderr_tail,
            stderr_thread,
            api_key: spec.api_key,
        }))
    }
}

#[derive(Default)]
struct Inner {
    process: Option<Box<dyn RunningServer>>,
    starting: bool,
    last_error: Option<String>,
    last_failed_at: Option<Instant>,
}

type OnChange = Arc<dyn Fn() + Send + Sync>;

pub struct ServerState {
    /// Serializes `start()` and `stop()` so only one lifecycle operation runs at once.
    lifecycle: tokio::sync::Mutex<()>,
    /// Short-lived lock (never held across `.await`).
    inner: Mutex<Inner>,
    /// Tells the window something changed. A plain callback rather than an app
    /// handle: holding one links the whole window runtime into the test build.
    on_change: Mutex<Option<OnChange>>,
    spawner: Arc<dyn ServerSpawner>,
    timing: ServerTiming,
}

impl Default for ServerState {
    fn default() -> Self {
        Self {
            lifecycle: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner::default()),
            on_change: Mutex::new(None),
            spawner: Arc::new(SystemSpawner),
            timing: ServerTiming::default(),
        }
    }
}

impl ServerState {
    #[cfg(test)]
    pub(crate) fn with_spawner(spawner: Arc<dyn ServerSpawner>, timing: ServerTiming) -> Self {
        Self {
            lifecycle: tokio::sync::Mutex::new(()),
            inner: Mutex::new(Inner::default()),
            on_change: Mutex::new(None),
            spawner,
            timing,
        }
    }

    pub fn set_on_change(&self, notify: impl Fn() + Send + Sync + 'static) {
        *self.on_change.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(notify));
    }

    pub fn notify_changed(&self) {
        let notify = self
            .on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(notify) = notify {
            notify();
        }
    }

    fn recent_failure(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = inner.last_failed_at {
            if at.elapsed() < self.timing.failure_cooldown {
                return inner
                    .last_error
                    .clone()
                    .or_else(|| Some("Could not start the model server.".to_string()));
            }
        }
        None
    }

    /// Reap our owned child if it exited unexpectedly, updating `last_error`.
    /// Returns `(owns_live_process, died_now)`.
    fn check_process(&self) -> (bool, bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(proc) = inner.process.as_mut() else {
            return (false, false);
        };
        if proc.check_exited().is_some() {
            let line = proc.last_stderr_line();
            inner.process = None;
            inner.last_error = Some(match line {
                Some(detail) => format!("The model server stopped: {detail}"),
                None => "The model server stopped unexpectedly.".to_string(),
            });
            return (false, true);
        }
        (true, false)
    }

    fn is_starting(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .starting
    }

    fn last_error(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_error
            .clone()
    }

    fn set_error(&self, msg: String, remember_failure: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.last_error = Some(msg);
        if remember_failure {
            inner.last_failed_at = Some(Instant::now());
        }
    }

    /// Read current model server status without ever starting the server.
    pub async fn status(&self, state: &AppState) -> ModelServerStatus {
        let program_path = load_saved_program(&state.pool).await;
        let models_path = load_saved_models(&state.pool).await;
        let models_name = models_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_owned);
        let autostart = load_autostart(&state.pool).await;

        let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
            .await
            .ok()
            .flatten();
        let assistant_model = cfg
            .as_ref()
            .map(|c| c.model.trim())
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
        let base_url = cfg
            .as_ref()
            .map(|c| c.base_url.clone())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        let api_key = get_api_key(state).await.ok().flatten();

        let (owns_live, died_now) = self.check_process();
        if died_now {
            self.notify_changed();
        }

        if self.is_starting() {
            return ModelServerStatus {
                program_set: program_path.is_some(),
                models_set: models_path.is_some(),
                models_name,
                state: ServerRunState::Starting,
                error: None,
                autostart,
                models: Vec::new(),
                assistant_model,
            };
        }

        let (run_state, error, models) = match Router::new(&base_url, api_key) {
            Ok(router) => match router.models().await {
                Ok(list) => {
                    let models = list
                        .into_iter()
                        .map(|m| ServerModel {
                            id: m.id,
                            state: m.state,
                        })
                        .collect();
                    let s = if owns_live {
                        ServerRunState::Running
                    } else {
                        ServerRunState::Outside
                    };
                    (s, None, models)
                }
                Err(RouterError::Unauthorized) | Err(RouterError::Bad) => {
                    let s = if owns_live {
                        ServerRunState::Running
                    } else {
                        ServerRunState::Off
                    };
                    (s, Some(WRONG_KEY_MSG.to_string()), Vec::new())
                }
                Err(RouterError::Down) => {
                    if !owns_live && router.health().await {
                        (
                            ServerRunState::Off,
                            Some(WRONG_KEY_MSG.to_string()),
                            Vec::new(),
                        )
                    } else if owns_live {
                        (ServerRunState::Starting, self.last_error(), Vec::new())
                    } else {
                        (ServerRunState::Off, self.last_error(), Vec::new())
                    }
                }
                Err(_) => {
                    let s = if owns_live {
                        ServerRunState::Running
                    } else {
                        ServerRunState::Off
                    };
                    (s, self.last_error(), Vec::new())
                }
            },
            Err(e) => (
                if owns_live {
                    ServerRunState::Running
                } else {
                    ServerRunState::Off
                },
                Some(e.to_string()),
                Vec::new(),
            ),
        };

        ModelServerStatus {
            program_set: program_path.is_some(),
            models_set: models_path.is_some(),
            models_name,
            state: run_state,
            error,
            autostart,
            models,
            assistant_model,
        }
    }

    /// Manually start the server (ignores the 60s background failure cooldown).
    /// Returns `Ok(true)` if a new process was spawned, `Ok(false)` if one was
    /// already answering with our key.
    pub async fn start(
        &self,
        state: &AppState,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<bool, String> {
        let _guard = self.lifecycle.lock().await;
        self.start_locked(state, keep_going, false).await
    }

    /// Called by `engine::with_model_timed`: starts the server only when it is
    /// down, autostart is on, both paths are configured, and no start failed
    /// within the last 60 seconds. Returns `Ok(true)` when this call spawned
    /// the server (so the caller can reload config if a new key was generated).
    pub async fn ensure_running_for_engine(
        &self,
        state: &AppState,
        router: &Router,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<bool, String> {
        if router.health().await {
            return Ok(false);
        }
        if !load_autostart(&state.pool).await {
            return Ok(false);
        }
        if load_saved_program(&state.pool).await.is_none()
            || load_saved_models(&state.pool).await.is_none()
        {
            return Ok(false);
        }

        let _guard = self.lifecycle.lock().await;
        if !keep_going() {
            return Err("Stopped.".to_string());
        }
        if router.health().await {
            return Ok(false);
        }
        if let Some(err) = self.recent_failure() {
            return Err(err);
        }
        self.start_locked(state, keep_going, true).await
    }

    async fn start_locked(
        &self,
        state: &AppState,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        respect_cooldown: bool,
    ) -> Result<bool, String> {
        if !keep_going() {
            return Err("Stopped.".to_string());
        }
        if respect_cooldown {
            if let Some(err) = self.recent_failure() {
                return Err(err);
            }
        }

        let (_owns_live, died_now) = self.check_process();
        if died_now {
            self.notify_changed();
        }

        let (base_url, api_key) = ensure_config(state).await?;
        let router = Router::new(&base_url, Some(api_key.clone())).map_err(|e| e.to_string())?;

        // Already answering? Never start a second copy.
        match router.models().await {
            Ok(_) => return Ok(false),
            Err(RouterError::Unauthorized) | Err(RouterError::Bad) => {
                self.set_error(WRONG_KEY_MSG.to_string(), true);
                self.notify_changed();
                return Err(WRONG_KEY_MSG.to_string());
            }
            Err(RouterError::Down) => {
                if router.health().await {
                    self.set_error(WRONG_KEY_MSG.to_string(), true);
                    self.notify_changed();
                    return Err(WRONG_KEY_MSG.to_string());
                }
            }
            Err(_) => {}
        }

        let program = load_saved_program(&state.pool)
            .await
            .ok_or_else(|| "Choose llama-server first.".to_string())?;
        let models = load_saved_models(&state.pool)
            .await
            .ok_or_else(|| "Choose your models list (.ini) or folder first.".to_string())?;

        let check_program = program.clone();
        let check_models = models.clone();
        let models_kind = tokio::task::spawn_blocking(move || {
            validate_llama_server_path(&check_program)?;
            validate_models_path(&check_models)
        })
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|err| {
            self.set_error(err.clone(), true);
            self.notify_changed();
            err
        })?;

        let (host, port) = host_and_port(&base_url)?;
        let args = build_args(&models, models_kind, &host, port)?;
        let cwd = program
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.starting = true;
            inner.last_error = None;
        }
        self.notify_changed();

        let spawner = self.spawner.clone();
        let spec = SpawnSpec {
            program,
            args,
            cwd,
            api_key,
        };
        let mut child = match tokio::task::spawn_blocking(move || spawner.spawn(spec)).await {
            Ok(Ok(proc)) => proc,
            Ok(Err(err)) => {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.starting = false;
                inner.last_error = Some(err.clone());
                inner.last_failed_at = Some(Instant::now());
                drop(inner);
                self.notify_changed();
                return Err(err);
            }
            Err(_) => {
                let err = "Could not start llama-server.".to_string();
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.starting = false;
                inner.last_error = Some(err.clone());
                inner.last_failed_at = Some(Instant::now());
                drop(inner);
                self.notify_changed();
                return Err(err);
            }
        };

        let deadline = Instant::now() + self.timing.start_timeout;
        let stop_timeout = self.timing.stop_timeout;
        loop {
            if !keep_going() {
                let _ = tokio::task::spawn_blocking(move || child.stop(stop_timeout)).await;
                self.inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .starting = false;
                self.notify_changed();
                return Err("Stopped.".to_string());
            }

            if child.check_exited().is_some() {
                let msg = match child.last_stderr_line() {
                    Some(line) => format!("The model server stopped while starting: {line}"),
                    None => "The model server stopped while starting.".to_string(),
                };
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.starting = false;
                inner.last_error = Some(msg.clone());
                inner.last_failed_at = Some(Instant::now());
                drop(inner);
                self.notify_changed();
                return Err(msg);
            }

            if router.health().await {
                if child.check_exited().is_some() {
                    let msg = match child.last_stderr_line() {
                        Some(line) => format!("The model server stopped while starting: {line}"),
                        None => "The model server stopped while starting.".to_string(),
                    };
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.starting = false;
                    inner.last_error = Some(msg.clone());
                    inner.last_failed_at = Some(Instant::now());
                    drop(inner);
                    self.notify_changed();
                    return Err(msg);
                }
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.starting = false;
                inner.process = Some(child);
                inner.last_error = None;
                inner.last_failed_at = None;
                drop(inner);
                self.notify_changed();
                return Ok(true);
            }

            let now = Instant::now();
            if now >= deadline {
                let _ = tokio::task::spawn_blocking(move || child.stop(stop_timeout)).await;
                let msg = "The model server took too long to start.".to_string();
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.starting = false;
                inner.last_error = Some(msg.clone());
                inner.last_failed_at = Some(Instant::now());
                drop(inner);
                self.notify_changed();
                return Err(msg);
            }
            tokio::time::sleep(self.timing.poll_interval.min(deadline - now)).await;
        }
    }

    /// Stop our own server (never an outside one). Refuses while a chat
    /// answer is being written; a background job is cancelled.
    pub async fn stop(&self, state: &AppState) -> Result<(), String> {
        let _busy = state
            .assistant
            .claim()
            .await
            .ok_or_else(|| BUSY_MSG.to_string())?;
        let (owns_live, died_now) = self.check_process();
        if died_now {
            self.notify_changed();
        }
        if !owns_live {
            return Ok(());
        }
        engine::unload_owned_unlocked(state).await;
        self.stop_process_only().await;
        Ok(())
    }

    /// Called on app exit strictly after `assistant::engine::shut_down` finishes.
    pub async fn stop_at_exit(&self) {
        self.stop_process_only().await;
    }

    async fn stop_process_only(&self) {
        let _guard = self.lifecycle.lock().await;
        let proc = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.starting = false;
            inner.last_error = None;
            inner.last_failed_at = None;
            inner.process.take()
        };
        if let Some(mut child) = proc {
            let timeout = self.timing.stop_timeout;
            let _ = tokio::task::spawn_blocking(move || child.stop(timeout)).await;
            self.notify_changed();
        }
    }

    /// User-triggered load through the router. Unloads any other active model
    /// first. Does NOT mark the loaded model as "loaded by Astryn", so idle
    /// unload in `engine.rs` will never touch it.
    pub async fn load_model(&self, state: &AppState, model: &str) -> Result<(), String> {
        let id = model.trim();
        if id.is_empty() {
            return Err("Choose a model.".to_string());
        }
        let _busy = state
            .assistant
            .claim()
            .await
            .ok_or_else(|| BUSY_MSG.to_string())?;
        let router = router_from_saved_config(state).await?;
        let list = router.models().await.map_err(|e| e.to_string())?;
        let others: Vec<String> = list
            .iter()
            .filter(|m| m.id != id && is_active(m.state))
            .map(|m| m.id.clone())
            .collect();
        for other in &others {
            router.unload(other).await.map_err(|e| e.to_string())?;
            engine::clear_owned_if(&state.assistant, other);
        }
        if !others.is_empty() {
            for _ in 0..UNLOAD_POLL_CHECKS {
                match router.models().await {
                    Ok(next) if next.iter().any(|m| m.id != id && is_active(m.state)) => {
                        tokio::time::sleep(UNLOAD_POLL_DELAY).await;
                    }
                    _ => break,
                }
            }
        }
        // Only start loading if not already loaded or loading.
        let already_active = list.iter().find(|m| m.id == id).is_some_and(|m| {
            matches!(
                m.state,
                ModelState::Loaded | ModelState::Loading | ModelState::Sleeping
            )
        });
        if !already_active {
            router.load(id).await.map_err(|e| e.to_string())?;
        }
        self.notify_changed();
        Ok(())
    }

    /// User-triggered unload through the router. Refuses while the assistant is writing.
    pub async fn unload_model(&self, state: &AppState, model: &str) -> Result<(), String> {
        let id = model.trim();
        if id.is_empty() {
            return Err("Choose a model.".to_string());
        }
        let _busy = state
            .assistant
            .claim()
            .await
            .ok_or_else(|| BUSY_MSG.to_string())?;
        let router = router_from_saved_config(state).await?;
        router.unload(id).await.map_err(|e| e.to_string())?;
        engine::clear_owned_if(&state.assistant, id);
        self.notify_changed();
        Ok(())
    }

    /// Save the chosen assistant model in the existing LLM config, keeping
    /// the address and stored API key untouched.
    pub async fn set_assistant_model(&self, state: &AppState, model: &str) -> Result<(), String> {
        let id = model.trim();
        if id.is_empty() {
            return Err("Choose a model.".to_string());
        }
        let base_url = get_llm_config_logic(state.secret_store.clone(), &state.pool)
            .await
            .map_err(|e| e.to_string())?
            .map(|c| c.base_url)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            base_url,
            id.to_string(),
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
        self.notify_changed();
        Ok(())
    }
}

pub fn expected_server_name() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

fn has_expected_server_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let expected = expected_server_name();
    if cfg!(windows) {
        name.eq_ignore_ascii_case(expected)
    } else {
        name == expected
    }
}

pub fn parse_saved_llama_server(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Choose {} from llama.cpp.", expected_server_name()));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() || !has_expected_server_name(&path) {
        return Err(format!("Choose {} from llama.cpp.", expected_server_name()));
    }
    Ok(path)
}

pub fn validate_llama_server_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !has_expected_server_name(path) {
        return Err(format!("Choose {} from llama.cpp.", expected_server_name()));
    }
    if !path.is_file() {
        return Err("That file can't be read.".to_string());
    }
    Ok(())
}

pub fn parse_saved_models(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Choose a models list (.ini) or folder.".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("Choose a models list (.ini) or folder.".to_string());
    }
    Ok(path)
}

fn has_ini_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
}

fn has_gguf_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
}

fn folder_has_gguf(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && has_gguf_extension(&p) {
            return true;
        }
        if p.is_dir() {
            if let Ok(sub) = std::fs::read_dir(&p) {
                for s in sub.flatten() {
                    let sp = s.path();
                    if sp.is_file() && has_gguf_extension(&sp) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn validate_models_file_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !has_ini_extension(path) {
        return Err("Choose an .ini models list file.".to_string());
    }
    if !path.is_file() {
        return Err("That file can't be read.".to_string());
    }
    Ok(())
}

pub fn validate_models_folder_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !path.is_dir() {
        return Err("That folder can't be read.".to_string());
    }
    if !folder_has_gguf(path) {
        return Err("That folder has no .gguf model files.".to_string());
    }
    Ok(())
}

pub fn validate_models_path(path: &Path) -> Result<ModelsKind, String> {
    if !path.is_absolute() {
        return Err("Choose a models list (.ini) or folder.".to_string());
    }
    if path.is_file() && has_ini_extension(path) {
        return Ok(ModelsKind::Preset);
    }
    if path.is_dir() {
        if !folder_has_gguf(path) {
            return Err("That folder has no .gguf model files.".to_string());
        }
        return Ok(ModelsKind::Dir);
    }
    Err("Choose an .ini models list or a folder with .gguf files.".to_string())
}

pub async fn load_saved_program(pool: &SqlitePool) -> Option<PathBuf> {
    let raw = db::load_setting(pool, LLAMA_SERVER_PATH_KEY).await.ok()??;
    parse_saved_llama_server(&raw).ok()
}

pub async fn load_saved_models(pool: &SqlitePool) -> Option<PathBuf> {
    let raw = db::load_setting(pool, LLAMA_MODELS_KEY).await.ok()??;
    parse_saved_models(&raw).ok()
}

pub async fn load_autostart(pool: &SqlitePool) -> bool {
    db::load_setting(pool, LLAMA_AUTOSTART_KEY)
        .await
        .ok()
        .flatten()
        .as_deref()
        != Some("false")
}

pub async fn save_autostart(pool: &SqlitePool, enabled: bool) -> Result<(), String> {
    db::save_setting(
        pool,
        LLAMA_AUTOSTART_KEY,
        if enabled { "true" } else { "false" },
    )
    .await
    .map_err(|_| "Internal error.".to_string())
}

pub fn host_and_port(base_url: &str) -> Result<(String, u16), String> {
    // Reuse Router's loopback-only checks first.
    Router::new(base_url, None).map_err(|e| e.to_string())?;
    let url = Url::parse(base_url.trim()).map_err(|_| RouterError::NotLocal.to_string())?;
    let raw_host = url
        .host_str()
        .ok_or_else(|| RouterError::NotLocal.to_string())?;
    let host = if raw_host == "localhost" {
        "127.0.0.1".to_string()
    } else if let Some(inner) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        inner.to_string()
    } else {
        raw_host.to_string()
    };
    let port = url.port().unwrap_or(80);
    Ok((host, port))
}

pub fn build_args(
    models_path: &Path,
    kind: ModelsKind,
    host: &str,
    port: u16,
) -> Result<Vec<String>, String> {
    let models = models_path
        .to_str()
        .ok_or_else(|| "That models path isn't valid UTF-8.".to_string())?;
    let flag = match kind {
        ModelsKind::Preset => "--models-preset",
        ModelsKind::Dir => "--models-dir",
    };
    Ok(vec![
        flag.to_string(),
        models.to_string(),
        "--models-max".to_string(),
        "1".to_string(),
        "--host".to_string(),
        host.to_string(),
        "--port".to_string(),
        port.to_string(),
        "--cors-origins".to_string(),
        "localhost".to_string(),
    ])
}

fn path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:[a-z]:[\\/][^\s"'<>|]+|\\\\[^\s"'<>|]+|/(?:[^\s/"'<>|]+/)+[^\s"'<>|]*)"#,
        )
        .expect("valid path regex")
    })
}

/// Take the last non-empty line from stderr bytes, remove filesystem paths and
/// any occurrence of `api_key`, collapse whitespace, and cap at 200 characters.
pub fn sanitize_stderr_line(bytes: &[u8], api_key: &str) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let last = text.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let without_key = if api_key.is_empty() {
        last.to_string()
    } else {
        last.replace(api_key, "")
    };
    let without_paths = path_regex().replace_all(&without_key, "");
    let collapsed = without_paths
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let clipped: String = collapsed.chars().take(STDERR_LINE_MAX_CHARS).collect();
    let trimmed = clipped.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

async fn get_api_key(state: &AppState) -> Result<Option<String>, String> {
    let store = state.secret_store.clone();
    tokio::task::spawn_blocking(move || store.get(LLM_API_KEY_ACCOUNT))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())
}

async fn router_from_saved_config(state: &AppState) -> Result<Router, String> {
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
        .await
        .map_err(|e| e.to_string())?;
    let base_url = cfg
        .map(|c| c.base_url)
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let api_key = get_api_key(state).await?;
    Router::new(&base_url, api_key).map_err(|e| e.to_string())
}

/// Ensure a llama.cpp base URL and API key exist before starting the server.
async fn ensure_config(state: &AppState) -> Result<(String, String), String> {
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
        .await
        .map_err(|e| e.to_string())?;
    let base_url = match cfg {
        Some(c) => c.base_url,
        None => {
            db::save_setting(&state.pool, LLM_PROVIDER_KEY, LLAMACPP_PROVIDER)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            db::save_setting(&state.pool, LLM_BASE_URL_KEY, DEFAULT_BASE_URL)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            DEFAULT_BASE_URL.to_string()
        }
    };
    let existing_key = get_api_key(state).await?.filter(|k| !k.is_empty());
    let api_key = match existing_key {
        Some(k) => k,
        None => {
            let generated = crate::phone::store::new_token()
                .ok_or_else(|| "Could not generate a key.".to_string())?;
            let store = state.secret_store.clone();
            let to_store = generated.clone();
            tokio::task::spawn_blocking(move || store.set(LLM_API_KEY_ACCOUNT, &to_store))
                .await
                .map_err(|_| "Internal error.".to_string())?
                .map_err(|_| "Could not access secure storage.".to_string())?;
            generated
        }
    };
    Ok((base_url, api_key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::engine::{save_settings, with_model_timed, Settings};
    use crate::assistant::router::LoadTiming;
    use crate::commands::test_state;
    use crate::modules::ModuleId;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    fn fast_timing() -> ServerTiming {
        ServerTiming {
            start_timeout: Duration::from_secs(2),
            stop_timeout: Duration::from_secs(1),
            poll_interval: Duration::from_millis(10),
            failure_cooldown: Duration::from_secs(60),
        }
    }

    fn always() -> bool {
        true
    }

    async fn read_request(sock: &mut TcpStream) -> Option<(String, Option<String>, String)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let line = head.lines().next()?.trim_end_matches('\r').to_string();
        let auth = head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("authorization")
                .then(|| v.trim().to_string())
        });
        let content_len = head
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body =
            String::from_utf8_lossy(&buf[header_end..(header_end + content_len).min(buf.len())])
                .into_owned();
        Some((line, auth, body))
    }

    /// In-process fake llama-server router listening on `127.0.0.1:0`.
    struct FakeHttpServer {
        url: String,
        stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
        loaded: Arc<Mutex<Option<String>>>,
        unloads: Arc<Mutex<Vec<String>>>,
    }

    impl FakeHttpServer {
        async fn start(expected_key: Option<String>, initial_loaded: Option<&str>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
            let loaded = Arc::new(Mutex::new(initial_loaded.map(str::to_owned)));
            let unloads = Arc::new(Mutex::new(Vec::new()));
            let loaded_ref = loaded.clone();
            let unloads_ref = unloads.clone();

            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => break,
                        res = listener.accept() => {
                            let Ok((mut sock, _)) = res else { break };
                            let Some((line, auth, body)) = read_request(&mut sock).await else {
                                continue;
                            };
                            let (status, payload) = if line.starts_with("GET /health ") {
                                ("200 OK", json!({ "status": "ok" }))
                            } else {
                                let authed = match expected_key.as_deref() {
                                    None => true,
                                    Some(k) => auth.as_deref() == Some(&format!("Bearer {k}")),
                                };
                                if !authed {
                                    ("401 Unauthorized", json!({ "error": "unauthorized" }))
                                } else if line.starts_with("GET /models ") {
                                    let cur = loaded_ref.lock().unwrap().clone();
                                    let st = if cur.as_deref() == Some("m1") { "loaded" } else { "unloaded" };
                                    ("200 OK", json!({ "data": [{ "id": "m1", "status": { "value": st } }] }))
                                } else if line.starts_with("POST /models/load ") {
                                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                                    *loaded_ref.lock().unwrap() = v.get("model").and_then(Value::as_str).map(str::to_owned);
                                    ("200 OK", json!({ "success": true }))
                                } else if line.starts_with("POST /models/unload ") {
                                    let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                                    if let Some(m) = v.get("model").and_then(Value::as_str) {
                                        unloads_ref.lock().unwrap().push(m.to_string());
                                    }
                                    *loaded_ref.lock().unwrap() = None;
                                    ("200 OK", json!({ "success": true }))
                                } else {
                                    ("404 Not Found", json!({}))
                                }
                            };
                            let bytes = payload.to_string();
                            let resp = format!(
                                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                                bytes.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                            let _ = sock.flush().await;
                        }
                    }
                }
            });

            Self {
                url: format!("http://{addr}"),
                stop_tx: Some(stop_tx),
                loaded,
                unloads,
            }
        }

        fn shutdown(&mut self) {
            if let Some(tx) = self.stop_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    struct FakeRunning {
        alive: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
        exit_immediately: bool,
        stderr: Option<String>,
        http: Option<FakeHttpServer>,
    }

    impl RunningServer for FakeRunning {
        fn check_exited(&mut self) -> Option<String> {
            if self.exit_immediately || !self.alive.load(Ordering::SeqCst) {
                self.alive.store(false, Ordering::SeqCst);
                Some("exit status: 1".to_string())
            } else {
                None
            }
        }

        fn last_stderr_line(&self) -> Option<String> {
            self.stderr.clone()
        }

        fn stop(&mut self, _timeout: Duration) {
            self.alive.store(false, Ordering::SeqCst);
            self.stopped.store(true, Ordering::SeqCst);
            if let Some(http) = self.http.as_mut() {
                http.shutdown();
            }
        }
    }

    struct FakeSpawner {
        calls: Arc<AtomicUsize>,
        specs: Arc<Mutex<Vec<SpawnSpec>>>,
        stopped: Arc<AtomicBool>,
        mode: FakeMode,
    }

    #[derive(Clone)]
    enum FakeMode {
        /// Starts a real in-process HTTP server bound to the port from `spec.args`.
        Healthy { listener_port: u16 },
        /// Exits immediately with a stderr line.
        DieWhileStarting(String),
        /// Fails to spawn.
        FailSpawn(String),
    }

    impl ServerSpawner for FakeSpawner {
        fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn RunningServer>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.specs.lock().unwrap().push(spec.clone());
            match &self.mode {
                FakeMode::FailSpawn(msg) => Err(msg.clone()),
                FakeMode::DieWhileStarting(line) => Ok(Box::new(FakeRunning {
                    alive: Arc::new(AtomicBool::new(false)),
                    stopped: self.stopped.clone(),
                    exit_immediately: true,
                    stderr: Some(line.clone()),
                    http: None,
                })),
                FakeMode::Healthy { listener_port } => {
                    let key = spec.api_key.clone();
                    let port = *listener_port;
                    // Bind a dedicated listener on a background thread runtime so the
                    // fake server answers `/health` and `/models` with `spec.api_key`.
                    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
                    let loaded = Arc::new(Mutex::new(None::<String>));
                    let loaded_ref = loaded.clone();
                    let addr = format!("127.0.0.1:{port}");
                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread()
                            .enable_io()
                            .enable_time()
                            .build()
                            .unwrap();
                        rt.block_on(async move {
                            let Ok(listener) = TcpListener::bind(&addr).await else {
                                return;
                            };
                            loop {
                                tokio::select! {
                                    _ = &mut stop_rx => break,
                                    res = listener.accept() => {
                                        let Ok((mut sock, _)) = res else { break };
                                        let Some((line, auth, body)) = read_request(&mut sock).await else {
                                            continue;
                                        };
                                        let (status, payload) = if line.starts_with("GET /health ") {
                                            ("200 OK", json!({ "status": "ok" }))
                                        } else if auth.as_deref() != Some(&format!("Bearer {key}")) {
                                            ("401 Unauthorized", json!({}))
                                        } else if line.starts_with("GET /models ") {
                                            let st = if loaded_ref.lock().unwrap().as_deref() == Some("m1") { "loaded" } else { "unloaded" };
                                            ("200 OK", json!({ "data": [{ "id": "m1", "status": { "value": st } }] }))
                                        } else if line.starts_with("POST /models/load ") {
                                            let v: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                                            *loaded_ref.lock().unwrap() = v.get("model").and_then(Value::as_str).map(str::to_owned);
                                            ("200 OK", json!({}))
                                        } else if line.starts_with("POST /models/unload ") {
                                            *loaded_ref.lock().unwrap() = None;
                                            ("200 OK", json!({}))
                                        } else {
                                            ("404 Not Found", json!({}))
                                        };
                                        let bytes = payload.to_string();
                                        let resp = format!(
                                            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                                            bytes.len()
                                        );
                                        let _ = sock.write_all(resp.as_bytes()).await;
                                        let _ = sock.flush().await;
                                    }
                                }
                            }
                        });
                    });
                    Ok(Box::new(FakeRunning {
                        alive: Arc::new(AtomicBool::new(true)),
                        stopped: self.stopped.clone(),
                        exit_immediately: false,
                        stderr: None,
                        http: Some(FakeHttpServer {
                            url: format!("http://127.0.0.1:{port}"),
                            stop_tx: Some(stop_tx),
                            loaded,
                            unloads: Arc::new(Mutex::new(Vec::new())),
                        }),
                    }))
                }
            }
        }
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    async fn setup_paths(state: &AppState, dir: &Path) -> (PathBuf, PathBuf) {
        let bin = dir.join(expected_server_name());
        std::fs::write(&bin, b"fake").unwrap();
        let ini = dir.join("models.ini");
        std::fs::write(&ini, b"[m1]\n").unwrap();
        db::save_setting(&state.pool, LLAMA_SERVER_PATH_KEY, bin.to_str().unwrap())
            .await
            .unwrap();
        db::save_setting(&state.pool, LLAMA_MODELS_KEY, ini.to_str().unwrap())
            .await
            .unwrap();
        (bin, ini)
    }

    async fn setup_state(
        spawner: Arc<dyn ServerSpawner>,
        base_url: &str,
        key: Option<&str>,
    ) -> (tempfile::TempDir, AppState) {
        let (dir, mut state) = test_state(&[ModuleId::Llm]).await;
        state.model_server = ServerState::with_spawner(spawner, fast_timing());
        setup_paths(&state, dir.path()).await;
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            base_url.to_string(),
            "m1".to_string(),
            key.map(str::to_owned),
        )
        .await
        .unwrap();
        save_settings(
            &state.pool,
            &Settings {
                enabled: true,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        (dir, state)
    }

    #[tokio::test]
    async fn start_sets_running_passes_key_only_via_env_and_stops_cleanly() {
        let port = free_port();
        let calls = Arc::new(AtomicUsize::new(0));
        let specs = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(AtomicBool::new(false));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: specs.clone(),
            stopped: stopped.clone(),
            mode: FakeMode::Healthy {
                listener_port: port,
            },
        });

        let (_dir, state) = setup_state(
            spawner,
            &format!("http://127.0.0.1:{port}"),
            Some("top-secret"),
        )
        .await;

        let spawned = state.model_server.start(&state, &always).await.unwrap();
        assert!(spawned);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let st = state.model_server.status(&state).await;
        assert_eq!(st.state, ServerRunState::Running);
        assert_eq!(st.error, None);
        assert_eq!(st.models_name.as_deref(), Some("models.ini"));
        assert_eq!(st.models.len(), 1);
        assert_eq!(st.models[0].id, "m1");

        // Key must never appear in the argument list.
        let recorded = specs.lock().unwrap();
        assert!(recorded[0].args.iter().all(|a| !a.contains("top-secret")));
        assert_eq!(recorded[0].api_key, "top-secret");
        drop(recorded);

        state.model_server.stop(&state).await.unwrap();
        assert!(stopped.load(Ordering::SeqCst));
        let after = state.model_server.status(&state).await;
        assert_eq!(after.state, ServerRunState::Off);
    }

    #[tokio::test]
    async fn already_answering_server_is_outside_and_never_stopped() {
        let mut outside = FakeHttpServer::start(Some("k".to_string()), Some("m1")).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: stopped.clone(),
            mode: FakeMode::FailSpawn("should not spawn".to_string()),
        });
        let (_dir, state) = setup_state(spawner, &outside.url, Some("k")).await;

        let st = state.model_server.status(&state).await;
        assert_eq!(st.state, ServerRunState::Outside);
        assert_eq!(st.error, None);

        let spawned = state.model_server.start(&state, &always).await.unwrap();
        assert!(!spawned);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        state.model_server.stop(&state).await.unwrap();
        assert!(!stopped.load(Ordering::SeqCst));
        assert!(outside.unloads.lock().unwrap().is_empty());
        assert_eq!(outside.loaded.lock().unwrap().as_deref(), Some("m1"));
        outside.shutdown();
    }

    #[tokio::test]
    async fn wrong_key_reports_clear_error_without_spawning() {
        let mut outside = FakeHttpServer::start(Some("other-key".to_string()), None).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::FailSpawn("should not spawn".to_string()),
        });
        let (_dir, state) = setup_state(spawner, &outside.url, Some("our-key")).await;

        let st = state.model_server.status(&state).await;
        assert_eq!(st.state, ServerRunState::Off);
        assert_eq!(st.error.as_deref(), Some(WRONG_KEY_MSG));

        let err = state.model_server.start(&state, &always).await.unwrap_err();
        assert_eq!(err, WRONG_KEY_MSG);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        outside.shutdown();
    }

    #[tokio::test]
    async fn dying_while_starting_returns_sanitized_stderr_line() {
        let port = free_port();
        let spawner = Arc::new(FakeSpawner {
            calls: Arc::new(AtomicUsize::new(0)),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::DieWhileStarting("out of memory".to_string()),
        });
        let (_dir, state) =
            setup_state(spawner, &format!("http://127.0.0.1:{port}"), Some("k")).await;

        let err = state.model_server.start(&state, &always).await.unwrap_err();
        assert_eq!(
            err,
            "The model server stopped while starting: out of memory"
        );
        let st = state.model_server.status(&state).await;
        assert_eq!(st.state, ServerRunState::Off);
        assert_eq!(st.error.as_deref(), Some(err.as_str()));
    }

    #[tokio::test]
    async fn with_model_autostarts_once_for_two_concurrent_calls() {
        let port = free_port();
        let calls = Arc::new(AtomicUsize::new(0));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::Healthy {
                listener_port: port,
            },
        });
        let (_dir, state) =
            setup_state(spawner, &format!("http://127.0.0.1:{port}"), Some("k")).await;
        let state = Arc::new(state);
        let lt = LoadTiming {
            poll: Duration::from_millis(10),
            limit: Duration::from_secs(2),
        };

        let s1 = state.clone();
        let s2 = state.clone();
        let (r1, r2) = tokio::join!(
            with_model_timed(&s1, false, lt, &always, |_, m| async move { Ok(m) }),
            with_model_timed(&s2, false, lt, &always, |_, m| async move { Ok(m) }),
        );
        assert_eq!(r1.unwrap(), "m1");
        assert_eq!(r2.unwrap(), "m1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        state.model_server.stop_at_exit().await;
    }

    #[tokio::test]
    async fn with_model_uses_key_generated_during_autostart() {
        let port = free_port();
        let specs = Arc::new(Mutex::new(Vec::new()));
        let spawner = Arc::new(FakeSpawner {
            calls: Arc::new(AtomicUsize::new(0)),
            specs: specs.clone(),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::Healthy {
                listener_port: port,
            },
        });
        let (_dir, state) = setup_state(spawner, &format!("http://127.0.0.1:{port}"), None).await;
        assert!(state
            .secret_store
            .get(LLM_API_KEY_ACCOUNT)
            .unwrap()
            .is_none());

        let lt = LoadTiming {
            poll: Duration::from_millis(10),
            limit: Duration::from_secs(2),
        };
        let model = with_model_timed(&state, false, lt, &always, |_, m| async move { Ok(m) })
            .await
            .unwrap();
        assert_eq!(model, "m1");

        let saved_key = state
            .secret_store
            .get(LLM_API_KEY_ACCOUNT)
            .unwrap()
            .expect("autostart should store a generated key");
        assert!(!saved_key.is_empty());
        let recorded = specs.lock().unwrap();
        assert_eq!(recorded[0].api_key, saved_key);
        assert!(recorded[0].args.iter().all(|a| !a.contains(&saved_key)));
        drop(recorded);

        state.model_server.stop_at_exit().await;
    }

    #[tokio::test]
    async fn autostart_off_does_not_spawn() {
        let port = free_port();
        let calls = Arc::new(AtomicUsize::new(0));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::Healthy {
                listener_port: port,
            },
        });
        let (_dir, state) =
            setup_state(spawner, &format!("http://127.0.0.1:{port}"), Some("k")).await;
        save_autostart(&state.pool, false).await.unwrap();

        let lt = LoadTiming {
            poll: Duration::from_millis(10),
            limit: Duration::from_millis(200),
        };
        let err = with_model_timed(&state, false, lt, &always, |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        assert_eq!(err, RouterError::Down.to_string());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn start_failure_is_remembered_for_cooldown() {
        let port = free_port();
        let calls = Arc::new(AtomicUsize::new(0));
        let spawner = Arc::new(FakeSpawner {
            calls: calls.clone(),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::FailSpawn("boom".to_string()),
        });
        let (_dir, state) =
            setup_state(spawner, &format!("http://127.0.0.1:{port}"), Some("k")).await;
        let lt = LoadTiming {
            poll: Duration::from_millis(10),
            limit: Duration::from_millis(200),
        };
        let e1 = with_model_timed(&state, false, lt, &always, |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        let e2 = with_model_timed(&state, false, lt, &always, |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        assert_eq!(e1, "boom");
        assert_eq!(e2, "boom");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stop_and_unload_are_refused_while_busy() {
        let mut outside = FakeHttpServer::start(Some("k".to_string()), Some("m1")).await;
        let spawner = Arc::new(FakeSpawner {
            calls: Arc::new(AtomicUsize::new(0)),
            specs: Arc::new(Mutex::new(Vec::new())),
            stopped: Arc::new(AtomicBool::new(false)),
            mode: FakeMode::FailSpawn("unused".to_string()),
        });
        let (_dir, state) = setup_state(spawner, &outside.url, Some("k")).await;

        let busy_guard = state.assistant.busy.lock().await;
        assert_eq!(state.model_server.stop(&state).await.unwrap_err(), BUSY_MSG);
        assert_eq!(
            state
                .model_server
                .unload_model(&state, "m1")
                .await
                .unwrap_err(),
            BUSY_MSG
        );
        drop(busy_guard);
        outside.shutdown();
    }

    #[test]
    fn validates_paths_and_sanitizes_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let good_bin = dir.path().join(expected_server_name());
        std::fs::write(&good_bin, b"bin").unwrap();
        assert!(validate_llama_server_path(&good_bin).is_ok());

        let bad_bin = dir.path().join("other.exe");
        std::fs::write(&bad_bin, b"bin").unwrap();
        assert!(validate_llama_server_path(&bad_bin).is_err());

        let ini = dir.path().join("models.ini");
        std::fs::write(&ini, b"[a]\n").unwrap();
        assert_eq!(validate_models_path(&ini).unwrap(), ModelsKind::Preset);

        let empty_dir = dir.path().join("empty");
        std::fs::create_dir(&empty_dir).unwrap();
        assert!(validate_models_folder_path(&empty_dir).is_err());

        let gguf_dir = dir.path().join("ggufs");
        std::fs::create_dir_all(gguf_dir.join("sub")).unwrap();
        std::fs::write(gguf_dir.join("sub").join("model.gguf"), b"g").unwrap();
        assert_eq!(validate_models_path(&gguf_dir).unwrap(), ModelsKind::Dir);

        let cleaned = sanitize_stderr_line(
            b"line1\nfailed loading C:\\models\\big.gguf with secret-key\n\n",
            "secret-key",
        )
        .unwrap();
        assert!(!cleaned.contains("C:\\models"));
        assert!(!cleaned.contains("secret-key"));
        assert!(cleaned.contains("failed loading"));

        let long = format!("x{}", "a".repeat(300));
        let clipped = sanitize_stderr_line(long.as_bytes(), "").unwrap();
        assert_eq!(clipped.chars().count(), STDERR_LINE_MAX_CHARS);
    }
}
