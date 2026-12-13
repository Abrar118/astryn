//! Report-generator commands: AI provider config (provider, base URL and model
//! in the settings table, optional API key in the keychain), the per-kind
//! section choice, and report generation. The URL/model aren't secrets; the API
//! key never returns to TS.

use serde::Serialize;
use sqlx::SqlitePool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{AppState, CmdError, LLM_API_KEY_ACCOUNT};
use crate::db;
use crate::generators::facts::{self, FactScope, ReportKind, WindowArgs};
use crate::generators::llm::{self, ChatRequest, LlmClient, LlmError};
use crate::generators::presets::{self, PresetInfo, Probe};
use crate::generators::sections::{self, SectionInfo};
use crate::local_llm::{self, LocalLlm};
use crate::modules::ModuleId;
use crate::secrets::SecretStore;

pub(crate) const LLM_BASE_URL_KEY: &str = "llm_base_url";
pub(crate) const LLM_MODEL_KEY: &str = "llm_model";
pub(crate) const LLM_PROVIDER_KEY: &str = "llm_provider";

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LlmConfig {
    /// A preset id, `custom`, or `local` (see `generators::presets`).
    pub provider: String,
    /// Empty for the on-device model.
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReportResult {
    /// Deterministic markdown facts — always present, the offline fallback.
    pub fact_sheet: String,
    /// The LLM's prose (think-spans stripped); None when no endpoint is
    /// configured or the LLM pass failed.
    pub llm_text: Option<String>,
    /// Sanitized reason the LLM pass was skipped mid-flight, if it failed.
    pub llm_error: Option<String>,
    pub model: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct TokenEvent {
    gen_id: u64,
    token: String,
}

async fn secret_get(
    store: &Arc<dyn SecretStore>,
    account: &'static str,
) -> Result<Option<String>, CmdError> {
    let s = store.clone();
    tokio::task::spawn_blocking(move || s.get(account))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

async fn secret_delete(store: &Arc<dyn SecretStore>) -> Result<(), CmdError> {
    let s = store.clone();
    tokio::task::spawn_blocking(move || s.delete(LLM_API_KEY_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

/// Empty-string settings count as unset (settings rows are never deleted).
async fn load_setting_nonempty(pool: &SqlitePool, key: &str) -> Result<Option<String>, CmdError> {
    Ok(db::load_setting(pool, key)
        .await
        .map_err(|_| CmdError::Internal)?
        .filter(|v| !v.trim().is_empty()))
}

/// The saved provider: the stored id, or `custom` for a config saved before
/// providers existed (a base URL with no provider), or None when unconfigured.
async fn current_provider(pool: &SqlitePool) -> Result<Option<String>, CmdError> {
    let stored = load_setting_nonempty(pool, LLM_PROVIDER_KEY)
        .await?
        .filter(|p| presets::is_known(p));
    if stored.is_some() {
        return Ok(stored);
    }
    Ok(load_setting_nonempty(pool, LLM_BASE_URL_KEY)
        .await?
        .map(|_| presets::CUSTOM.to_string()))
}

pub async fn get_llm_config_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
) -> Result<Option<LlmConfig>, CmdError> {
    let Some(provider) = current_provider(pool).await? else {
        return Ok(None);
    };
    if provider == presets::LOCAL {
        return Ok(Some(LlmConfig {
            provider,
            base_url: String::new(),
            model: local_llm::MODEL_ID.to_string(),
            has_api_key: false,
        }));
    }
    let Some(base_url) = load_setting_nonempty(pool, LLM_BASE_URL_KEY).await? else {
        return Ok(None);
    };
    let model = load_setting_nonempty(pool, LLM_MODEL_KEY)
        .await?
        .unwrap_or_default();
    let has_api_key = secret_get(&store, LLM_API_KEY_ACCOUNT).await?.is_some();
    Ok(Some(LlmConfig {
        provider,
        base_url,
        model,
        has_api_key,
    }))
}

/// Save provider + endpoint + model; `api_key: Some(key)` also stores the key
/// (pasted once, never echoed back), `None` leaves a stored key untouched —
/// unless the provider changed, when the old key is dropped so it can never be
/// sent to a different service. The on-device provider needs no URL or key,
/// only the downloaded model (`local_present`).
pub async fn set_llm_config_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    provider: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
    local_present: bool,
) -> Result<LlmConfig, CmdError> {
    if !presets::is_known(&provider) {
        return Err(CmdError::InvalidInput);
    }
    let local = provider == presets::LOCAL;
    let (base_url, model) = if local {
        if !local_present {
            return Err(CmdError::InvalidInput);
        }
        (String::new(), local_llm::MODEL_ID.to_string())
    } else {
        let base_url = base_url.trim().to_string();
        let model = model.trim().to_string();
        if model.is_empty()
            || !(base_url.starts_with("http://") || base_url.starts_with("https://"))
        {
            return Err(CmdError::InvalidInput);
        }
        (base_url, model)
    };
    let previous = current_provider(pool).await?;
    for (key, value) in [
        (LLM_PROVIDER_KEY, &provider),
        (LLM_BASE_URL_KEY, &base_url),
        (LLM_MODEL_KEY, &model),
    ] {
        db::save_setting(pool, key, value)
            .await
            .map_err(|_| CmdError::Internal)?;
    }
    let new_key = api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty() && !local);
    match new_key {
        Some(key) => {
            let s = store.clone();
            tokio::task::spawn_blocking(move || s.set(LLM_API_KEY_ACCOUNT, &key))
                .await
                .map_err(|_| CmdError::Internal)?
                .map_err(|_| CmdError::SecretStore)?;
        }
        None if local || previous.as_deref() != Some(provider.as_str()) => {
            secret_delete(&store).await?
        }
        None => {}
    }
    let has_api_key = secret_get(&store, LLM_API_KEY_ACCOUNT).await?.is_some();
    Ok(LlmConfig {
        provider,
        base_url,
        model,
        has_api_key,
    })
}

pub async fn clear_llm_config_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
) -> Result<(), CmdError> {
    for key in [LLM_PROVIDER_KEY, LLM_BASE_URL_KEY, LLM_MODEL_KEY] {
        db::save_setting(pool, key, "")
            .await
            .map_err(|_| CmdError::Internal)?;
    }
    secret_delete(&store).await
}

fn llm_error_text(e: LlmError) -> String {
    match e {
        LlmError::Network => "Couldn't reach the AI endpoint.".to_string(),
        LlmError::Api => "The AI endpoint rejected the request.".to_string(),
        LlmError::Malformed => "The AI endpoint returned an unexpected response.".to_string(),
        LlmError::Canceled => "Superseded by a newer generation.".to_string(),
        LlmError::LocalModel => {
            "The on-device model couldn't run. Download it again in Settings.".to_string()
        }
    }
}

/// The provider picker list (static; nothing here is secret).
#[tauri::command]
pub fn get_llm_presets() -> Vec<PresetInfo> {
    presets::list()
}

#[tauri::command]
pub async fn get_llm_config(state: State<'_, AppState>) -> Result<Option<LlmConfig>, CmdError> {
    get_llm_config_logic(state.secret_store.clone(), &state.pool).await
}

#[tauri::command]
pub async fn set_llm_config(
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
    provider: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<LlmConfig, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    set_llm_config_logic(
        state.secret_store.clone(),
        &state.pool,
        provider,
        base_url,
        model,
        api_key,
        local.model_present(),
    )
    .await
}

#[tauri::command]
pub async fn clear_llm_config(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    clear_llm_config_logic(state.secret_store.clone(), &state.pool).await
}

/// Settings "Test" probe: the provider's models list where it has one, else a
/// 1-token chat call. Returns the model ids found (none for a chat probe).
#[tauri::command]
pub async fn test_llm_connection(
    state: State<'_, AppState>,
    local: State<'_, Arc<LocalLlm>>,
) -> Result<Vec<String>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
        .await?
        .ok_or(CmdError::LlmNotConfigured)?;
    if cfg.provider == presets::LOCAL {
        return if local.model_present() {
            Ok(vec![cfg.model])
        } else {
            Err(CmdError::LlmNotConfigured)
        };
    }
    let api_key = secret_get(&state.secret_store, LLM_API_KEY_ACCOUNT).await?;
    let client = LlmClient::new().map_err(|_| CmdError::Internal)?;
    let probed = match presets::probe(&cfg.provider) {
        Probe::Models => {
            client
                .list_models(
                    &llm::models_url_for(&cfg.provider, &cfg.base_url),
                    api_key.as_deref(),
                )
                .await
        }
        Probe::Chat => client
            .ping_chat(
                &llm::chat_url(&cfg.provider, &cfg.base_url),
                api_key.as_deref(),
                &cfg.model,
            )
            .await
            .map(|()| Vec::new()),
    };
    probed.map_err(|e| match e {
        LlmError::Network => CmdError::Network,
        _ => CmdError::LlmApi,
    })
}

/// The sections on offer for `kind` (those whose modules are active) and
/// which of them are chosen.
#[tauri::command]
pub async fn get_report_sections(
    state: State<'_, AppState>,
    kind: ReportKind,
) -> Result<Vec<SectionInfo>, CmdError> {
    state.require(crate::modules::ModuleId::Reports)?;
    let enabled = state.modules_read().enabled.clone();
    sections::list_info(&state.pool, kind, &enabled)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn set_report_sections(
    state: State<'_, AppState>,
    kind: ReportKind,
    ids: Vec<String>,
) -> Result<Vec<SectionInfo>, CmdError> {
    state.require(crate::modules::ModuleId::Reports)?;
    let enabled = state.modules_read().enabled.clone();
    sections::save_selection(&state.pool, kind, &ids, &enabled)
        .await
        .map_err(|_| CmdError::Internal)?;
    sections::list_info(&state.pool, kind, &enabled)
        .await
        .map_err(|_| CmdError::Internal)
}

/// Stop generation `gen_id` (the model is dropped as soon as it notices).
/// Does nothing if a newer generation already took over.
#[tauri::command]
pub async fn cancel_report(state: State<'_, AppState>, gen_id: u64) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Reports)?;
    let _ = state
        .llm_generation
        .compare_exchange(gen_id, 0, Ordering::SeqCst, Ordering::SeqCst);
    Ok(())
}

/// Assemble the report facts from the cache (only the sections the user
/// chose, from every active tracker and code host) and render the fact sheet.
/// Shared by `generate_report` and the MCP `get_report` tool.
pub(crate) async fn build_facts(
    state: &AppState,
    args: WindowArgs,
) -> Result<(facts::ReportFacts, String), CmdError> {
    let enabled = state.modules_read().enabled.clone();
    let chosen = sections::load_selected(&state.pool, args.kind, &enabled)
        .await
        .map_err(|_| CmdError::Internal)?;
    if chosen.is_empty() {
        return Err(CmdError::InvalidInput);
    }
    // One fact source per active tracker; Linear needs its cached viewer.
    let mut sources = Vec::new();
    let mut viewer_name = None;
    if state.module_active(ModuleId::Linear) {
        if let Some((viewer_id, name)) = db::load_me(&state.pool)
            .await
            .map_err(|_| CmdError::Internal)?
        {
            sources.push(facts::FactSource::Linear { viewer_id });
            viewer_name = Some(name);
        }
    }
    if state.module_active(ModuleId::LocalTasks) {
        sources.push(facts::FactSource::LocalTasks);
    }
    if state.module_active(ModuleId::GoogleTasks) {
        sources.push(facts::FactSource::GoogleTasks);
    }
    if state.module_active(ModuleId::Jira) {
        // Jira's identity is cached by sync; before the first sync there is nothing to report.
        if let Some((viewer_id, _)) = db::jira::load_viewer(&state.pool)
            .await
            .map_err(|_| CmdError::Internal)?
        {
            sources.push(facts::FactSource::Jira { viewer_id });
        }
    }
    if sources.is_empty() {
        return Err(CmdError::NotConfigured);
    }
    let viewer_name = viewer_name.unwrap_or_else(|| "Me".to_string());
    let f = facts::assemble(
        &state.pool,
        FactScope {
            sources: &sources,
            pr_tables: &sections::pr_tables(&enabled),
            sections: chosen,
        },
        &viewer_name,
        args,
    )
    .await
    .map_err(|_| CmdError::Internal)?;
    let fact_sheet = facts::render_fact_sheet(&f);
    Ok((f, fact_sheet))
}

/// Assemble facts from the cache (only the sections the user chose, from every
/// active tracker and code host), then (when AI is configured) stream the
/// prose to the UI as `report:token` events. The facts always come back even
/// if the AI pass fails — the report degrades, never errors away.
#[tauri::command]
pub async fn generate_report(
    app: AppHandle,
    state: State<'_, AppState>,
    args: WindowArgs,
    gen_id: u64,
) -> Result<ReportResult, CmdError> {
    state.require(crate::modules::ModuleId::Reports)?;
    // Claim the generation slot first: any newer generate_report supersedes us,
    // and cancel_report can stop us even while facts are being assembled.
    state.llm_generation.store(gen_id, Ordering::SeqCst);

    let (f, fact_sheet) = build_facts(&state, args).await?;

    let cfg = if state.module_active(ModuleId::Llm) {
        get_llm_config_logic(state.secret_store.clone(), &state.pool).await?
    } else {
        None
    };
    let Some(cfg) = cfg else {
        return Ok(ReportResult {
            fact_sheet,
            llm_text: None,
            llm_error: None,
            model: None,
        });
    };
    let (system, user) = facts::build_prompt(&f, &fact_sheet);

    let result = if cfg.provider == presets::LOCAL {
        // Loaded for this report only; dropped the moment it ends or is cancelled.
        let (alive, sink) = (app.clone(), app.clone());
        app.state::<Arc<LocalLlm>>()
            .generate(
                system,
                user,
                move || {
                    alive
                        .state::<AppState>()
                        .llm_generation
                        .load(Ordering::SeqCst)
                        == gen_id
                },
                move |token| {
                    let _ = sink.emit(
                        "report:token",
                        TokenEvent {
                            gen_id,
                            token: token.to_string(),
                        },
                    );
                },
            )
            .await
    } else {
        let api_key = secret_get(&state.secret_store, LLM_API_KEY_ACCOUNT).await?;
        let client = LlmClient::new().map_err(|_| CmdError::Internal)?;
        let generation = &state.llm_generation;
        client
            .stream_chat(
                ChatRequest {
                    chat_url: &llm::chat_url(&cfg.provider, &cfg.base_url),
                    api_key: api_key.as_deref(),
                    model: &cfg.model,
                    system: &system,
                    user: &user,
                },
                || generation.load(Ordering::SeqCst) == gen_id,
                |token| {
                    let _ = app.emit(
                        "report:token",
                        TokenEvent {
                            gen_id,
                            token: token.to_string(),
                        },
                    );
                },
            )
            .await
    };

    let (llm_text, llm_error) = match result {
        Ok(text) => (Some(text), None),
        Err(e) => (None, Some(llm_error_text(e))),
    };
    Ok(ReportResult {
        fact_sheet,
        llm_text,
        llm_error,
        model: Some(cfg.model),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn config_roundtrip_and_key_flag() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());

        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            None
        );

        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "custom".into(),
            "http://localhost:11434".into(),
            "phi4-mini-reasoning:latest".into(),
            None,
            false,
        )
        .await
        .unwrap();
        assert!(!saved.has_api_key);

        let got = get_llm_config_logic(store.clone(), &pool)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.base_url, "http://localhost:11434");
        assert_eq!(got.model, "phi4-mini-reasoning:latest");

        // Second save WITH a key sets the flag; the key itself is never returned.
        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "custom".into(),
            "https://api.openai.com".into(),
            "gpt-4o-mini".into(),
            Some("sk-secret".into()),
            false,
        )
        .await
        .unwrap();
        assert!(saved.has_api_key);
        // Re-save WITHOUT a key keeps the stored key.
        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "custom".into(),
            "https://api.openai.com".into(),
            "gpt-4o-mini".into(),
            None,
            false,
        )
        .await
        .unwrap();
        assert!(saved.has_api_key);
    }

    #[tokio::test]
    async fn set_rejects_bad_input() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        for (url, model) in [
            ("localhost:11434", "m"), // no scheme
            ("http://ok", ""),        // empty model
            ("", "m"),
        ] {
            let r = set_llm_config_logic(
                store.clone(),
                &pool,
                "custom".into(),
                url.into(),
                model.into(),
                None,
                false,
            )
            .await;
            assert!(matches!(r, Err(CmdError::InvalidInput)), "{url} {model}");
        }
        assert_eq!(get_llm_config_logic(store, &pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn clear_wipes_config_and_key() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        set_llm_config_logic(
            store.clone(),
            &pool,
            "custom".into(),
            "http://localhost:11434".into(),
            "phi4".into(),
            Some("k".into()),
            false,
        )
        .await
        .unwrap();

        clear_llm_config_logic(store.clone(), &pool).await.unwrap();
        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            None
        );
        assert!(store.get(LLM_API_KEY_ACCOUNT).unwrap().is_none());
    }

    #[tokio::test]
    async fn switching_provider_drops_the_old_key_but_resaving_keeps_it() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let save = |provider: &str, key: Option<&str>| {
            set_llm_config_logic(
                store.clone(),
                &pool,
                provider.into(),
                "https://example.test/v1".into(),
                "m".into(),
                key.map(Into::into),
                false,
            )
        };
        assert!(save("openai", Some("sk-openai")).await.unwrap().has_api_key);
        // Same provider, no key typed: the stored key stays.
        assert!(save("openai", None).await.unwrap().has_api_key);
        // Another provider with no key typed must not inherit the OpenAI key.
        let deepseek = save("deepseek", None).await.unwrap();
        assert_eq!(deepseek.provider, "deepseek");
        assert!(!deepseek.has_api_key);
        assert!(store.get(LLM_API_KEY_ACCOUNT).unwrap().is_none());
    }

    #[tokio::test]
    async fn local_provider_needs_the_model_and_has_no_url_or_key() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let save = |present: bool| {
            set_llm_config_logic(
                store.clone(),
                &pool,
                "local".into(),
                "ignored".into(),
                "ignored".into(),
                Some("ignored".into()),
                present,
            )
        };
        assert!(matches!(save(false).await, Err(CmdError::InvalidInput)));
        let cfg = save(true).await.unwrap();
        assert_eq!(cfg.base_url, "");
        assert_eq!(cfg.model, local_llm::MODEL_ID);
        assert!(!cfg.has_api_key);
        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            Some(cfg)
        );
    }

    #[tokio::test]
    async fn a_config_saved_before_providers_existed_reads_as_custom() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        db::save_setting(&pool, LLM_BASE_URL_KEY, "http://localhost:11434")
            .await
            .unwrap();
        db::save_setting(&pool, LLM_MODEL_KEY, "phi4")
            .await
            .unwrap();
        let cfg = get_llm_config_logic(store, &pool).await.unwrap().unwrap();
        assert_eq!(cfg.provider, "custom");
    }
}
