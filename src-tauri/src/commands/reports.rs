//! Report-generator commands: llama.cpp config (provider, base URL and model
//! in the settings table, optional API key in the keychain), the per-kind
//! section choice, and report generation. The URL/model aren't secrets; the API
//! key never returns to TS.

use serde::Serialize;
use serde_json::json;
use sqlx::SqlitePool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

use super::{AppState, CmdError, LLM_API_KEY_ACCOUNT};
use crate::assistant::engine;
use crate::assistant::router::{ChatEvent, Router, RouterError};
use crate::db;
use crate::generators::facts::{self, FactScope, ReportKind, WindowArgs};
use crate::generators::sections::{self, SectionInfo};
use crate::modules::ModuleId;
use crate::secrets::SecretStore;

pub(crate) const LLM_BASE_URL_KEY: &str = "llm_base_url";
pub(crate) const LLM_MODEL_KEY: &str = "llm_model";
pub(crate) const LLM_PROVIDER_KEY: &str = "llm_provider";
pub(crate) const LLAMACPP_PROVIDER: &str = "llamacpp";

/// A weekly review is much longer than the assistant brief.
const REPORT_LIMIT: Duration = Duration::from_secs(180);
const REPORT_MAX_TOKENS: u32 = 2_500;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LlmConfig {
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReportResult {
    /// Deterministic markdown facts — always present, the offline fallback.
    pub fact_sheet: String,
    /// The LLM's prose (think-spans stripped); None when not configured, the
    /// assistant is off, or the LLM pass failed.
    pub llm_text: Option<String>,
    /// Sanitized reason the LLM pass failed, if it ran and failed.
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

/// Load the llama.cpp config. Any saved config whose provider is missing or
/// not `"llamacpp"` counts as not configured so its key is never sent anywhere.
pub async fn get_llm_config_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
) -> Result<Option<LlmConfig>, CmdError> {
    if load_setting_nonempty(pool, LLM_PROVIDER_KEY)
        .await?
        .as_deref()
        != Some(LLAMACPP_PROVIDER)
    {
        return Ok(None);
    }
    let Some(base_url) = load_setting_nonempty(pool, LLM_BASE_URL_KEY).await? else {
        return Ok(None);
    };
    let model = load_setting_nonempty(pool, LLM_MODEL_KEY)
        .await?
        .unwrap_or_default();
    let has_api_key = secret_get(&store, LLM_API_KEY_ACCOUNT).await?.is_some();
    Ok(Some(LlmConfig {
        base_url,
        model,
        has_api_key,
    }))
}

/// Save llama.cpp endpoint + model; `api_key: Some(key)` also stores the key
/// (pasted once, never echoed back), `None` leaves a stored key untouched —
/// unless the address changed (or the previous config wasn't llama.cpp), when
/// the old key is dropped so it can never be sent to a different server.
pub async fn set_llm_config_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<LlmConfig, CmdError> {
    let base_url = base_url.trim().to_string();
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err(CmdError::InvalidInput);
    }
    // Enforce the assistant Router's loopback-only address rules.
    Router::new(&base_url, None).map_err(|e| CmdError::Assistant(e.to_string()))?;

    let previous_base = if load_setting_nonempty(pool, LLM_PROVIDER_KEY)
        .await?
        .as_deref()
        == Some(LLAMACPP_PROVIDER)
    {
        load_setting_nonempty(pool, LLM_BASE_URL_KEY).await?
    } else {
        None
    };

    for (key, value) in [
        (LLM_PROVIDER_KEY, LLAMACPP_PROVIDER),
        (LLM_BASE_URL_KEY, base_url.as_str()),
        (LLM_MODEL_KEY, model.as_str()),
    ] {
        db::save_setting(pool, key, value)
            .await
            .map_err(|_| CmdError::Internal)?;
    }

    let new_key = api_key
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    match new_key {
        Some(key) => {
            let s = store.clone();
            tokio::task::spawn_blocking(move || s.set(LLM_API_KEY_ACCOUNT, &key))
                .await
                .map_err(|_| CmdError::Internal)?
                .map_err(|_| CmdError::SecretStore)?;
        }
        None if previous_base.as_deref() != Some(base_url.as_str()) => {
            secret_delete(&store).await?
        }
        None => {}
    }

    let has_api_key = secret_get(&store, LLM_API_KEY_ACCOUNT).await?.is_some();
    Ok(LlmConfig {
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

#[tauri::command]
pub async fn get_llm_config(state: State<'_, AppState>) -> Result<Option<LlmConfig>, CmdError> {
    get_llm_config_logic(state.secret_store.clone(), &state.pool).await
}

#[tauri::command]
pub async fn set_llm_config(
    state: State<'_, AppState>,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<LlmConfig, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    set_llm_config_logic(
        state.secret_store.clone(),
        &state.pool,
        base_url,
        model,
        api_key,
    )
    .await
}

#[tauri::command]
pub async fn clear_llm_config(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    clear_llm_config_logic(state.secret_store.clone(), &state.pool).await
}

/// Settings "Test" probe: lists models via the assistant Router (never loads one).
#[tauri::command]
pub async fn test_llm_connection(state: State<'_, AppState>) -> Result<Vec<String>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
        .await?
        .ok_or(CmdError::LlmNotConfigured)?;
    let api_key = secret_get(&state.secret_store, LLM_API_KEY_ACCOUNT).await?;
    let router = Router::new(&cfg.base_url, api_key).map_err(|e| match e {
        RouterError::NotLocal => CmdError::InvalidUrl,
        _ => CmdError::Internal,
    })?;
    let models = router.models().await.map_err(|e| match e {
        RouterError::Down | RouterError::Timeout => CmdError::Network,
        RouterError::NotLocal => CmdError::InvalidUrl,
        _ => CmdError::LlmApi,
    })?;
    Ok(models.into_iter().map(|m| m.id).collect())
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

/// Stop generation `gen_id` (the model stream stops as soon as it notices).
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
/// Shared by `generate_report` and the assistant `get_report` tool.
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

pub(crate) async fn generate_report_logic(
    state: &AppState,
    args: WindowArgs,
    gen_id: u64,
    on_token: &(dyn Fn(&str) + Send + Sync),
) -> Result<ReportResult, CmdError> {
    // Claim the generation slot first: any newer generate_report supersedes us,
    // and cancel_report can stop us even while facts are being assembled.
    state.llm_generation.store(gen_id, Ordering::SeqCst);

    let (f, fact_sheet) = build_facts(state, args).await?;

    let cfg = if state.module_active(ModuleId::Llm) {
        let assistant_on = engine::load_settings(&state.pool)
            .await
            .is_ok_and(|s| s.enabled);
        if assistant_on {
            get_llm_config_logic(state.secret_store.clone(), &state.pool)
                .await?
                .filter(|c| !c.model.trim().is_empty())
        } else {
            None
        }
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
    let body = json!({
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ],
        "temperature": 0.2,
        "max_tokens": REPORT_MAX_TOKENS,
        "chat_template_kwargs": { "enable_thinking": false },
    });

    let keep_going = || state.llm_generation.load(Ordering::SeqCst) == gen_id;
    let keep_ref: &(dyn Fn() -> bool + Send + Sync) = &keep_going;
    let result = engine::with_model(state, false, keep_ref, |router, model| async move {
        let mut sink = |event: ChatEvent| {
            if let ChatEvent::Text { delta } = event {
                on_token(&delta);
            }
        };
        let reply = router
            .chat(&model, body, REPORT_LIMIT, keep_ref, &mut sink)
            .await
            .map_err(|e| e.to_string())?;
        Ok(reply.text)
    })
    .await;

    let (llm_text, llm_error) = match result {
        Ok(text) => (Some(text), None),
        Err(e) => (None, Some(e)),
    };
    Ok(ReportResult {
        fact_sheet,
        llm_text,
        llm_error,
        model: Some(cfg.model),
    })
}

/// Assemble facts from the cache (only the sections the user chose, from every
/// active tracker and code host), then (when the LLM module, assistant, and
/// llama.cpp are all enabled/configured) stream the prose to the UI as
/// `report:token` events. Never unloads another loaded model.
#[tauri::command]
pub async fn generate_report(
    app: AppHandle,
    state: State<'_, AppState>,
    args: WindowArgs,
    gen_id: u64,
) -> Result<ReportResult, CmdError> {
    state.require(crate::modules::ModuleId::Reports)?;
    let emit_app = app.clone();
    let on_token = move |token: &str| {
        let _ = emit_app.emit(
            "report:token",
            TokenEvent {
                gen_id,
                token: token.to_string(),
            },
        );
    };
    generate_report_logic(&state, args, gen_id, &on_token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::router::tests::{models_json, serve, Scripted};
    use crate::commands::test_state;
    use crate::secrets::fake::FakeSecretStore;
    use serde_json::Value;
    use std::sync::Mutex;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn sample_window() -> WindowArgs {
        WindowArgs {
            kind: ReportKind::Daily,
            since: "2026-12-29T18:00:00.000Z".to_string(),
            since_label: "yesterday".to_string(),
            today: "2026-12-30".to_string(),
            title_date: "Wednesday, December 30".to_string(),
        }
    }

    async fn enable_assistant(state: &AppState) {
        engine::save_settings(
            &state.pool,
            &engine::Settings {
                enabled: true,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
    }

    async fn seed_linear_viewer(state: &AppState) {
        db::save_identity(&state.pool, "u_me", "Me", "org1", "Org", "org")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn config_roundtrip_key_flag_and_changed_address_drops_key() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());

        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            None
        );

        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "http://127.0.0.1:8080".into(),
            "qwen4-35b-a3b".into(),
            None,
        )
        .await
        .unwrap();
        assert!(!saved.has_api_key);
        assert_eq!(
            db::load_setting(&pool, LLM_PROVIDER_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some(LLAMACPP_PROVIDER)
        );

        let got = get_llm_config_logic(store.clone(), &pool)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.base_url, "http://127.0.0.1:8080");
        assert_eq!(got.model, "qwen4-35b-a3b");

        // Save WITH a key sets the flag; the key itself is never returned.
        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "http://127.0.0.1:8080".into(),
            "qwen4-35b-a3b".into(),
            Some("local-secret".into()),
        )
        .await
        .unwrap();
        assert!(saved.has_api_key);
        assert!(!serde_json::to_string(&saved)
            .unwrap()
            .contains("local-secret"));

        // Re-save same address without a key keeps the stored key.
        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "http://127.0.0.1:8080".into(),
            "other-model".into(),
            None,
        )
        .await
        .unwrap();
        assert!(saved.has_api_key);
        assert_eq!(
            store.get(LLM_API_KEY_ACCOUNT).unwrap().as_deref(),
            Some("local-secret")
        );

        // Changed address without a new key drops the stored key.
        let saved = set_llm_config_logic(
            store.clone(),
            &pool,
            "http://127.0.0.1:9090".into(),
            "other-model".into(),
            None,
        )
        .await
        .unwrap();
        assert!(!saved.has_api_key);
        assert!(store.get(LLM_API_KEY_ACCOUNT).unwrap().is_none());
    }

    #[tokio::test]
    async fn set_rejects_bad_and_non_loopback_addresses() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        for (url, model) in [
            ("localhost:8080", "m"),
            ("http://127.0.0.1:8080", ""),
            ("", "m"),
            ("https://api.openai.com/v1", "m"),
            ("http://192.168.1.5:8080", "m"),
            ("https://127.0.0.1:8080", "m"),
            ("http://user:pw@127.0.0.1:8080", "m"),
            ("http://127.0.0.1:8080/other", "m"),
            ("http://127.0.0.1.evil.com", "m"),
        ] {
            let r =
                set_llm_config_logic(store.clone(), &pool, url.into(), model.into(), None).await;
            assert!(r.is_err(), "expected refusal for {url:?} / {model:?}");
        }
        assert_eq!(get_llm_config_logic(store, &pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn non_llamacpp_or_missing_provider_counts_as_unconfigured() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        store.set(LLM_API_KEY_ACCOUNT, "sk-cloud").unwrap();
        db::save_setting(&pool, LLM_BASE_URL_KEY, "https://api.openai.com/v1")
            .await
            .unwrap();
        db::save_setting(&pool, LLM_MODEL_KEY, "gpt-4o-mini")
            .await
            .unwrap();

        // Missing provider.
        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            None
        );

        // Non-llamacpp provider.
        db::save_setting(&pool, LLM_PROVIDER_KEY, "openai")
            .await
            .unwrap();
        assert_eq!(
            get_llm_config_logic(store.clone(), &pool).await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn clear_wipes_config_and_key() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        set_llm_config_logic(
            store.clone(),
            &pool,
            "http://127.0.0.1:8080".into(),
            "qwen4-35b-a3b".into(),
            Some("k".into()),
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
    async fn report_with_assistant_off_llm_off_or_unconfigured_makes_no_request() {
        let (url, recorded) = serve(vec![], None).await;

        // Assistant off.
        let (_d1, state_off) =
            test_state(&[ModuleId::Reports, ModuleId::Linear, ModuleId::Llm]).await;
        seed_linear_viewer(&state_off).await;
        set_llm_config_logic(
            state_off.secret_store.clone(),
            &state_off.pool,
            url.clone(),
            "ours".into(),
            None,
        )
        .await
        .unwrap();
        let res = generate_report_logic(&state_off, sample_window(), 1, &|_| {})
            .await
            .unwrap();
        assert!(res.fact_sheet.contains("Daily scrum"));
        assert_eq!(res.llm_text, None);
        assert_eq!(res.llm_error, None);
        assert_eq!(res.model, None);

        // Llm module off (even with assistant enabled).
        let (_d2, state_no_llm) = test_state(&[ModuleId::Reports, ModuleId::Linear]).await;
        seed_linear_viewer(&state_no_llm).await;
        enable_assistant(&state_no_llm).await;
        set_llm_config_logic(
            state_no_llm.secret_store.clone(),
            &state_no_llm.pool,
            url,
            "ours".into(),
            None,
        )
        .await
        .unwrap();
        let res = generate_report_logic(&state_no_llm, sample_window(), 2, &|_| {})
            .await
            .unwrap();
        assert!(res.fact_sheet.contains("Daily scrum"));
        assert_eq!(res.llm_text, None);
        assert_eq!(res.llm_error, None);
        assert_eq!(res.model, None);

        assert!(recorded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn report_streams_through_fake_router_and_supports_cancel() {
        let (url, recorded) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "loaded", false)])),
                Scripted::sse(vec![
                    (
                        Duration::ZERO,
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"Done \"}}]}\n\n".to_vec(),
                    ),
                    (
                        Duration::ZERO,
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"today.\"}}]}\n\n".to_vec(),
                    ),
                    (Duration::ZERO, b"data: [DONE]\n\n".to_vec()),
                ]),
            ],
            None,
        )
        .await;
        let (_d, state) = test_state(&[ModuleId::Reports, ModuleId::Linear, ModuleId::Llm]).await;
        seed_linear_viewer(&state).await;
        enable_assistant(&state).await;
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            url,
            "ours".into(),
            None,
        )
        .await
        .unwrap();

        let tokens = Arc::new(Mutex::new(Vec::<String>::new()));
        let t = tokens.clone();
        let on_token = move |tok: &str| {
            t.lock().unwrap().push(tok.to_string());
        };
        let res = generate_report_logic(&state, sample_window(), 42, &on_token)
            .await
            .unwrap();
        assert!(res.fact_sheet.contains("Daily scrum"));
        assert_eq!(res.llm_text.as_deref(), Some("Done today."));
        assert_eq!(res.llm_error, None);
        assert_eq!(res.model.as_deref(), Some("ours"));
        assert!(!tokens.lock().unwrap().is_empty());
        assert_eq!(tokens.lock().unwrap().concat(), "Done today.");

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].line, "GET /models HTTP/1.1");
        assert_eq!(log[1].line, "POST /v1/chat/completions HTTP/1.1");
        let sent: Value = serde_json::from_str(&log[1].body).unwrap();
        assert_eq!(sent["model"], "ours");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["max_tokens"], REPORT_MAX_TOKENS);
        assert_eq!(sent["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(sent["messages"][0]["role"], "system");
        assert_eq!(sent["messages"][1]["role"], "user");
        drop(log);

        // Cancel stops the stream before later chunks.
        let (url2, _rec2) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "loaded", false)])),
                Scripted::sse(vec![
                    (
                        Duration::ZERO,
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"Part 1\"}}]}\n\n".to_vec(),
                    ),
                    (
                        Duration::from_millis(500),
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"Part 2\"}}]}\n\n".to_vec(),
                    ),
                ]),
            ],
            None,
        )
        .await;
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            url2,
            "ours".into(),
            None,
        )
        .await
        .unwrap();
        let cancel_gen = &state.llm_generation;
        let cancel_on_first = move |_: &str| {
            let _ = cancel_gen.compare_exchange(43, 0, Ordering::SeqCst, Ordering::SeqCst);
        };
        let cancelled = generate_report_logic(&state, sample_window(), 43, &cancel_on_first)
            .await
            .unwrap();
        assert_eq!(cancelled.llm_text, None);
        assert_eq!(cancelled.llm_error.as_deref(), Some("Stopped."));
    }

    #[tokio::test]
    async fn report_does_not_unload_another_model() {
        let (url, recorded) = serve(
            vec![Scripted::json(
                "200 OK",
                models_json(&[("other", "loaded", false), ("ours", "unloaded", false)]),
            )],
            None,
        )
        .await;
        let (_d, state) = test_state(&[ModuleId::Reports, ModuleId::Linear, ModuleId::Llm]).await;
        seed_linear_viewer(&state).await;
        enable_assistant(&state).await;
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            url,
            "ours".into(),
            None,
        )
        .await
        .unwrap();

        let res = generate_report_logic(&state, sample_window(), 7, &|_| {})
            .await
            .unwrap();
        assert!(res.fact_sheet.contains("Daily scrum"));
        assert_eq!(res.llm_text, None);
        assert_eq!(
            res.llm_error.as_deref(),
            Some("Another model is loaded: other")
        );
        assert_eq!(res.model.as_deref(), Some("ours"));

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].line, "GET /models HTTP/1.1");
    }
}
