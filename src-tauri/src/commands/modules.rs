//! Module management commands: list, enable/disable, and remove a module's data.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{Manager, State};

use super::bitbucket::{BITBUCKET_EMAIL_ACCOUNT, BITBUCKET_TOKEN_ACCOUNT};
use super::reports::{LLM_BASE_URL_KEY, LLM_MODEL_KEY, LLM_PROVIDER_KEY};
use super::{AppState, CmdError, GITHUB_TOKEN_ACCOUNT, LINEAR_KEY_ACCOUNT, LLM_API_KEY_ACCOUNT};
use crate::db;
use crate::modules::screens::{self, ScreenId, ScreenSwitch};
use crate::modules::{self, Capability, ModuleId, ModuleKind, ModuleState};
use crate::secrets::{SecretError, SecretStore};

const SLACK_ACCOUNTS: [&str; 2] = ["slack_user_token", "slack_cookie_d"];

/// Serializes module and screen writes so the persisted state and the in-memory
/// state are swapped together; overlapping writes could otherwise disagree.
/// One per process, like `AppState`.
static MODULES_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInfo {
    pub id: ModuleId,
    pub kind: ModuleKind,
    pub enabled: bool,
    pub available: bool,
    pub missing: Vec<Capability>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModulesView {
    pub onboarded: bool,
    pub modules: Vec<ModuleInfo>,
    /// Filled from `AppState::screens` by `modules_view`.
    pub disabled_screens: Vec<ScreenSwitch>,
}

pub fn list_modules_logic(state: &ModuleState) -> ModulesView {
    let modules = modules::all_ids()
        .map(|id| {
            let missing = modules::missing_capabilities(id, &state.enabled);
            ModuleInfo {
                id,
                kind: modules::spec(id).kind,
                enabled: state.enabled.contains(&id),
                available: missing.is_empty(),
                missing,
            }
        })
        .collect();
    ModulesView {
        onboarded: state.onboarded,
        modules,
        disabled_screens: Vec::new(),
    }
}

fn modules_view(state: &AppState) -> Result<ModulesView, CmdError> {
    let mut view = list_modules_logic(&*state.modules.read().map_err(|_| CmdError::Internal)?);
    view.disabled_screens = state
        .screens
        .read()
        .map_err(|_| CmdError::Internal)?
        .iter()
        .copied()
        .collect();
    Ok(view)
}

/// Ok unless `(module, screen)` is switched off. Reuses the module error: the frontend
/// already treats it as a silent cancellation.
pub fn require_screen_in(
    disabled: &BTreeSet<ScreenSwitch>,
    module: ModuleId,
    screen: ScreenId,
) -> Result<(), CmdError> {
    if disabled.contains(&ScreenSwitch { module, screen }) {
        Err(CmdError::ModuleDisabled)
    } else {
        Ok(())
    }
}

impl AppState {
    pub fn require_screen(&self, module: ModuleId, screen: ScreenId) -> Result<(), CmdError> {
        require_screen_in(
            &self.screens.read().unwrap_or_else(|e| e.into_inner()),
            module,
            screen,
        )
    }
}

/// Persist the new disabled-screen set, then swap it in.
pub async fn set_disabled_screens_logic(
    pool: &SqlitePool,
    current: &RwLock<BTreeSet<ScreenSwitch>>,
    switches: Vec<ScreenSwitch>,
) -> Result<(), CmdError> {
    let _w = MODULES_WRITE.lock().await;
    let next = switches.into_iter().collect::<BTreeSet<_>>();
    screens::save_disabled(pool, &next)
        .await
        .map_err(|_| CmdError::Internal)?;
    *current.write().map_err(|_| CmdError::Internal)? = next;
    Ok(())
}

/// Persist the new enabled set (marking the app onboarded) and return the
/// modules that were enabled before and are not any more.
pub async fn set_enabled_modules_logic(
    pool: &SqlitePool,
    modules: &RwLock<ModuleState>,
    ids: Vec<ModuleId>,
) -> Result<Vec<ModuleId>, CmdError> {
    let _w = MODULES_WRITE.lock().await;
    let next = ModuleState {
        enabled: ids.into_iter().collect::<BTreeSet<_>>(),
        onboarded: true,
    };
    modules::save_state(pool, &next)
        .await
        .map_err(|_| CmdError::Internal)?;
    let mut guard = modules.write().map_err(|_| CmdError::Internal)?;
    let disabled = guard
        .enabled
        .difference(&next.enabled)
        .copied()
        .collect::<Vec<_>>();
    *guard = next;
    Ok(disabled)
}

/// Run keychain work on the blocking pool; OS keychains can block for seconds.
async fn keychain(
    store: &Arc<dyn SecretStore>,
    f: impl FnOnce(&dyn SecretStore) -> Result<(), SecretError> + Send + 'static,
) -> Result<(), CmdError> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || f(store.as_ref()))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)
}

/// Delete a disabled module's cached data and stored credentials.
pub async fn remove_module_data_logic(
    pool: &SqlitePool,
    store: Arc<dyn SecretStore>,
    state: &ModuleState,
    id: ModuleId,
) -> Result<(), CmdError> {
    if state.enabled.contains(&id) {
        return Err(CmdError::InvalidInput);
    }
    let db_err = |_| CmdError::Internal;
    match id {
        ModuleId::Linear => {
            db::issues::wipe_workspace_cache(pool)
                .await
                .map_err(db_err)?;
            keychain(&store, |s| s.delete(LINEAR_KEY_ACCOUNT)).await?;
        }
        ModuleId::Github => {
            db::github::wipe_github_cache(pool).await.map_err(db_err)?;
            sqlx::query("DELETE FROM settings WHERE key = ?1")
                .bind(db::github::GITHUB_CLIENT_ID_KEY)
                .execute(pool)
                .await
                .map_err(db_err)?;
            keychain(&store, |s| s.delete(GITHUB_TOKEN_ACCOUNT)).await?;
        }
        ModuleId::Slack => {
            db::slack::wipe_slack_cache(pool).await.map_err(db_err)?;
            keychain(&store, |s| {
                SLACK_ACCOUNTS.iter().try_for_each(|a| s.delete(a))
            })
            .await?;
        }
        ModuleId::Llm => {
            crate::assistant::trace::forget();
            crate::assistant::trace::delete_settings(pool)
                .await
                .map_err(db_err)?;
            crate::assistant::knowledge::clear_data_dir(pool)
                .await
                .map_err(|_| CmdError::Internal)?;
            sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2, ?3)")
                .bind(LLM_BASE_URL_KEY)
                .bind(LLM_MODEL_KEY)
                .bind(LLM_PROVIDER_KEY)
                .execute(pool)
                .await
                .map_err(db_err)?;
            crate::assistant::store::wipe(pool).await.map_err(db_err)?;
            crate::phone::store::wipe(pool).await.map_err(db_err)?;
            sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
                .bind("assistant_model_place")
                .bind("assistant_remote_host")
                .execute(pool)
                .await
                .map_err(db_err)?;
            keychain(&store, |s| {
                [
                    LLM_API_KEY_ACCOUNT,
                    crate::phone::push::KEY_ACCOUNT,
                    crate::assistant::remote_model::SESSION_ACCOUNT,
                ]
                .iter()
                .try_for_each(|a| s.delete(a))?;
                crate::assistant::trace::delete_keys(s)
            })
            .await?;
        }
        ModuleId::Teams => {
            db::teams::remove_all_teams_data(pool)
                .await
                .map_err(db_err)?;
            keychain(&store, crate::teams::clear_refresh_token).await?;
        }
        ModuleId::Docs => {
            let mut tx = pool.begin().await.map_err(db_err)?;
            for t in [
                "docs_files",
                "docs_sync_meta",
                "docs_sources",
                "doc_links",
                "doc_chunks",
                "doc_indexed_files",
                "google_drive_files",
            ] {
                sqlx::query(&format!("DELETE FROM {t}"))
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
            tx.commit().await.map_err(db_err)?;
        }
        // The only copy of the user's tasks; the command wrapper snapshots them first.
        ModuleId::LocalTasks => {
            crate::local_tasks::db::wipe(pool)
                .await
                .map_err(|_| CmdError::Internal)?;
        }
        ModuleId::Bitbucket => {
            db::bitbucket::wipe_bitbucket_cache(pool)
                .await
                .map_err(db_err)?;
            keychain(&store, |s| {
                [BITBUCKET_TOKEN_ACCOUNT, BITBUCKET_EMAIL_ACCOUNT]
                    .iter()
                    .try_for_each(|a| s.delete(a))
            })
            .await?;
        }
        // The token goes first: the wipe forgets the host, and a token left behind
        // must never be sent to the default host instead of its own.
        ModuleId::Gitlab => {
            keychain(&store, |s| s.delete(super::gitlab::GITLAB_TOKEN_ACCOUNT)).await?;
            db::gitlab::wipe_gitlab_cache(pool).await.map_err(db_err)?;
        }
        // The Google account is shared by every Google module, so only this
        // module's cache goes; signing out is its own action in Settings.
        ModuleId::GoogleCalendar => {
            db::google::wipe_calendar_cache(pool)
                .await
                .map_err(db_err)?;
        }
        ModuleId::GoogleTasks => {
            db::google_tasks::wipe_tasks_cache(pool)
                .await
                .map_err(db_err)?;
        }
        ModuleId::Jira => {
            db::jira::wipe_all(pool).await.map_err(db_err)?;
            keychain(&store, |s| s.delete(super::jira::JIRA_TOKEN_ACCOUNT)).await?;
        }
        // The picked folders stay (Docs configuration); only what was fetched goes.
        ModuleId::GoogleDrive => {
            db::docs::wipe_gdrive_cache(pool).await.map_err(db_err)?;
        }
        ModuleId::GoogleChat => {
            db::google_chat::wipe_chat_cache(pool)
                .await
                .map_err(db_err)?;
        }
        ModuleId::Gmail => {
            db::gmail::wipe_gmail_cache(pool).await.map_err(db_err)?;
        }
        ModuleId::Clickup => {
            db::docs::wipe_clickup_cache(pool).await.map_err(db_err)?;
            keychain(&store, |s| s.delete(super::clickup::CLICKUP_TOKEN_ACCOUNT)).await?;
        }
        ModuleId::News => {
            crate::news::store::wipe(pool).await.map_err(db_err)?;
        }
        ModuleId::Files => {
            crate::files::store::wipe(pool).await.map_err(db_err)?;
        }
        // Nothing persisted: in-memory state or read live only.
        ModuleId::Reports | ModuleId::LinkPreviews | ModuleId::GoogleClassroom => {}
    }
    Ok(())
}

/// Remove a module's data while holding the module write lock, so the module
/// cannot be re-enabled between the "is it disabled?" check and the wipe.
/// The std read guard is released before any await; only the async lock spans the work.
pub async fn remove_module_data_locked(
    pool: &SqlitePool,
    store: Arc<dyn SecretStore>,
    modules: &RwLock<ModuleState>,
    id: ModuleId,
) -> Result<(), CmdError> {
    let _w = MODULES_WRITE.lock().await;
    let snapshot = modules.read().map_err(|_| CmdError::Internal)?.clone();
    remove_module_data_logic(pool, store, &snapshot, id).await
}

/// Generation counters of the providers whose in-flight work a disable cancels.
struct Generations<'a> {
    linear: &'a AtomicU64,
    github: &'a AtomicU64,
    slack: &'a AtomicU64,
    llm: &'a AtomicU64,
    teams: &'a AtomicU64,
}

/// Bump the generation counter of every disabled provider.
fn bump_generations(disabled: &[ModuleId], g: &Generations) {
    for id in disabled {
        let counter = match id {
            ModuleId::Linear => g.linear,
            ModuleId::Github => g.github,
            ModuleId::Slack => g.slack,
            ModuleId::Llm => g.llm,
            ModuleId::Teams => g.teams,
            _ => continue,
        };
        counter.fetch_add(1, Ordering::SeqCst);
    }
}

/// Disabling ClickUp invalidates an in-flight Doc sync (kept separate so the
/// shared signature above stays as other provider lanes extend it).
fn bump_clickup_generation(disabled: &[ModuleId], clickup: &AtomicU64) {
    if disabled.contains(&ModuleId::Clickup) {
        clickup.fetch_add(1, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn list_modules(state: State<'_, AppState>) -> Result<ModulesView, CmdError> {
    modules_view(&state)
}

#[tauri::command]
pub async fn set_disabled_screens(
    state: State<'_, AppState>,
    screens: Vec<serde_json::Value>,
) -> Result<ModulesView, CmdError> {
    let parsed: Vec<ScreenSwitch> = screens::parse_disabled_values(screens)
        .into_iter()
        .collect();
    set_disabled_screens_logic(&state.pool, &state.screens, parsed).await?;
    modules_view(&state)
}

#[tauri::command]
pub async fn set_enabled_modules(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    ids: Vec<ModuleId>,
) -> Result<ModulesView, CmdError> {
    let disabled = set_enabled_modules_logic(&state.pool, &state.modules, ids).await?;
    // Invalidate in-flight work of disabled providers so late writes are dropped.
    // No lock here: syncs hold their lock for their whole run, so waiting would
    // block the toggle without stopping the write; remove_module_data takes the lock.
    bump_generations(
        &disabled,
        &Generations {
            linear: &state.workspace_generation,
            github: &state.github_generation,
            slack: &state.slack_generation,
            llm: &state.llm_generation,
            teams: &state.teams_generation,
        },
    );
    if disabled.contains(&ModuleId::Bitbucket) {
        state.bitbucket.generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::Gitlab) {
        state.gitlab.generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::GoogleCalendar) {
        state
            .google
            .calendar_generation
            .fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::GoogleTasks) {
        state.google.tasks_generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::Jira) {
        state.jira.generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::GoogleDrive) {
        state.google.drive_generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::GoogleChat) {
        state.google.chat_generation.fetch_add(1, Ordering::SeqCst);
    }
    if disabled.contains(&ModuleId::Gmail) {
        state.google.gmail_generation.fetch_add(1, Ordering::SeqCst);
    }
    bump_clickup_generation(&disabled, &state.clickup_generation);
    if disabled.contains(&ModuleId::Llm) {
        crate::assistant::engine::shut_down(&state).await;
    }
    state.phone.apply(&app).await;
    modules_view(&state)
}

#[tauri::command]
pub async fn remove_module_data(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: ModuleId,
) -> Result<(), CmdError> {
    // Wait out any running sync of the owning provider so it cannot repopulate the wipe.
    let _g = match id {
        ModuleId::Linear => Some(state.workspace_lock.lock().await),
        ModuleId::Github | ModuleId::Docs => Some(state.github_lock.lock().await),
        ModuleId::Slack => Some(state.slack_lock.lock().await),
        ModuleId::Teams => Some(state.teams_lock.lock().await),
        ModuleId::Bitbucket => Some(state.bitbucket.lock.lock().await),
        ModuleId::Gitlab => Some(state.gitlab.lock.lock().await),
        ModuleId::Jira => Some(state.jira.lock.lock().await),
        ModuleId::Clickup => Some(state.clickup_lock.lock().await),
        ModuleId::GoogleCalendar => Some(state.google.calendar_lock.lock().await),
        ModuleId::GoogleTasks => Some(state.google.tasks_lock.lock().await),
        ModuleId::GoogleDrive => Some(state.google.drive_lock.lock().await),
        ModuleId::GoogleChat => Some(state.google.chat_lock.lock().await),
        ModuleId::Gmail => Some(state.google.gmail_lock.lock().await),
        ModuleId::News => Some(state.news.lock.lock().await),
        _ => None,
    };
    // Local tasks exist nowhere else: keep a final snapshot in the backups folder.
    let disabled = !state
        .modules
        .read()
        .map_err(|_| CmdError::Internal)?
        .enabled
        .contains(&id);
    if id == ModuleId::LocalTasks && disabled {
        let dir = super::local_tasks::backups_dir(&app)?;
        crate::local_tasks::backup::write_safety(&state.pool, &dir, "before-removal").await?;
    }
    if id == ModuleId::Github && disabled {
        *state.github_pending.lock().await = None;
    }
    if id == ModuleId::Llm && disabled {
        crate::assistant::engine::shut_down(&state).await;
        state.model_server.stop_at_exit().await;
        state.phone.stop().await;
    }
    if id == ModuleId::News && disabled {
        *state.news.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Ok(dir) = app.path().app_data_dir() {
            crate::news::image::wipe_dir(&dir).await;
        }
    }
    remove_module_data_locked(&state.pool, state.secret_store.clone(), &state.modules, id).await?;
    Ok(())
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

    fn state(ids: &[ModuleId]) -> ModuleState {
        ModuleState {
            enabled: ids.iter().copied().collect(),
            onboarded: true,
        }
    }

    #[test]
    fn list_reports_missing_tracker() {
        let view = list_modules_logic(&state(&[ModuleId::Reports]));
        let r = view
            .modules
            .iter()
            .find(|m| m.id == ModuleId::Reports)
            .unwrap();
        assert!(r.enabled && !r.available);
        assert_eq!(r.missing, vec![Capability::Tracker]);
    }

    #[tokio::test]
    async fn set_enabled_persists_and_marks_onboarded() {
        let (_d, pool) = pool().await;
        let lock = RwLock::new(ModuleState {
            enabled: [ModuleId::Linear, ModuleId::Github].into_iter().collect(),
            onboarded: false,
        });
        let disabled = set_enabled_modules_logic(&pool, &lock, vec![ModuleId::Linear])
            .await
            .unwrap();
        assert_eq!(disabled, vec![ModuleId::Github]);
        let loaded = modules::load_state(&pool).await.unwrap();
        assert_eq!(loaded, state(&[ModuleId::Linear]));
        assert_eq!(*lock.read().unwrap(), loaded);
    }

    #[tokio::test]
    async fn set_disabled_screens_persists_and_swaps() {
        let (_d, pool) = pool().await;
        let lock = RwLock::new(BTreeSet::new());
        let sw = ScreenSwitch {
            module: ModuleId::Linear,
            screen: ScreenId::Issues,
        };
        set_disabled_screens_logic(&pool, &lock, vec![sw, sw])
            .await
            .unwrap();
        let expected = BTreeSet::from([sw]);
        assert_eq!(*lock.read().unwrap(), expected);
        assert_eq!(screens::load_disabled(&pool).await.unwrap(), expected);
    }

    #[test]
    fn require_screen_rejects_only_disabled_pair() {
        let off = BTreeSet::from([ScreenSwitch {
            module: ModuleId::Linear,
            screen: ScreenId::Issues,
        }]);
        assert!(matches!(
            require_screen_in(&off, ModuleId::Linear, ScreenId::Issues),
            Err(CmdError::ModuleDisabled)
        ));
        assert!(require_screen_in(&off, ModuleId::Jira, ScreenId::Issues).is_ok());
    }

    #[test]
    fn view_serializes_disabled_screens_as_pairs() {
        let mut view = list_modules_logic(&state(&[]));
        view.disabled_screens = vec![ScreenSwitch {
            module: ModuleId::Linear,
            screen: ScreenId::Issues,
        }];
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(
            json["disabledScreens"],
            serde_json::json!([
                { "module": "linear", "screen": "list" }
            ])
        );
    }

    #[test]
    fn missing_linear_key_message_matches_the_frontend() {
        // src/lib/queries.ts LINEAR_KEY_MISSING_MESSAGE matches this text exactly.
        assert_eq!(
            CmdError::NotConfigured.to_string(),
            "No Linear key is configured."
        );
    }

    #[tokio::test]
    async fn removal_waits_for_module_writes_and_rechecks_state() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store.set("slack_user_token", "x").unwrap();
        let lock = RwLock::new(state(&[]));
        let held = MODULES_WRITE.lock().await;
        let pending = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            remove_module_data_locked(&pool, store.clone(), &lock, ModuleId::Slack),
        )
        .await;
        assert!(pending.is_err(), "removal ran during a module write");
        // The write re-enables Slack; the removal must see that and refuse.
        *lock.write().unwrap() = state(&[ModuleId::Slack]);
        drop(held);
        let r = remove_module_data_locked(&pool, store.clone(), &lock, ModuleId::Slack).await;
        assert!(matches!(r, Err(CmdError::InvalidInput)));
        assert!(store.get("slack_user_token").unwrap().is_some());
    }

    #[tokio::test]
    async fn module_writes_wait_for_the_previous_write() {
        let (_d, pool) = pool().await;
        let lock = RwLock::new(state(&[]));
        let held = MODULES_WRITE.lock().await;
        let pending = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            set_enabled_modules_logic(&pool, &lock, vec![ModuleId::Slack]),
        )
        .await;
        assert!(
            pending.is_err(),
            "write ran while another write held the lock"
        );
        drop(held);
        set_enabled_modules_logic(&pool, &lock, vec![ModuleId::Slack])
            .await
            .unwrap();
        let loaded = modules::load_state(&pool).await.unwrap();
        assert_eq!(*lock.read().unwrap(), loaded);
    }

    #[test]
    fn disabling_github_bumps_only_its_generation() {
        let (l, g, s, m, t) = (
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
        );
        let gens = Generations {
            linear: &l,
            github: &g,
            slack: &s,
            llm: &m,
            teams: &t,
        };
        bump_generations(&[ModuleId::Github, ModuleId::Docs], &gens);
        assert_eq!(g.load(Ordering::SeqCst), 1);
        assert_eq!(
            [&l, &s, &m, &t].map(|c| c.load(Ordering::SeqCst)),
            [0, 0, 0, 0]
        );
        bump_generations(&[ModuleId::Teams], &gens);
        assert_eq!(t.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn remove_teams_wipes_cache_config_and_token() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        crate::teams::save_refresh_token(store.as_ref(), &"r".repeat(1500)).unwrap();
        store.set("slack_user_token", "x").unwrap();
        db::teams::save_config(&pool, "cid", "organizations")
            .await
            .unwrap();
        db::teams::save_identity(&pool, "me", None).await.unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Teams)
            .await
            .unwrap();
        assert_eq!(
            crate::teams::load_refresh_token(store.as_ref()).unwrap(),
            None
        );
        assert!(store.get("slack_user_token").unwrap().is_some());
        assert_eq!(db::teams::load_config(&pool).await.unwrap(), None);
        assert_eq!(db::teams::load_identity(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn remove_github_wipes_cache_client_id_and_token() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store.set("github_token", "ghp").unwrap();
        store.set("slack_user_token", "x").unwrap();
        db::github::save_github_login(&pool, "octocat")
            .await
            .unwrap();
        db::github::save_github_client_id(&pool, "Ov23liTestClient1")
            .await
            .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Github)
            .await
            .unwrap();
        assert_eq!(store.get("github_token").unwrap(), None);
        assert!(store.get("slack_user_token").unwrap().is_some());
        assert_eq!(db::github::load_github_login(&pool).await.unwrap(), None);
        assert_eq!(
            db::github::load_github_client_id(&pool).await.unwrap(),
            None
        );
    }

    /// Records the thread every keychain call runs on.
    #[derive(Default)]
    struct ThreadRecordingStore {
        inner: FakeSecretStore,
        threads: std::sync::Mutex<Vec<std::thread::ThreadId>>,
    }

    impl SecretStore for ThreadRecordingStore {
        fn get(&self, a: &str) -> Result<Option<String>, crate::secrets::SecretError> {
            self.inner.get(a)
        }
        fn set(&self, a: &str, s: &str) -> Result<(), crate::secrets::SecretError> {
            self.inner.set(a, s)
        }
        fn delete(&self, a: &str) -> Result<(), crate::secrets::SecretError> {
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());
            self.inner.delete(a)
        }
    }

    #[tokio::test]
    async fn remove_runs_keychain_deletes_off_the_async_executor() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(ThreadRecordingStore::default());
        for id in [
            ModuleId::Linear,
            ModuleId::Slack,
            ModuleId::Teams,
            ModuleId::Bitbucket,
        ] {
            remove_module_data_logic(&pool, store.clone(), &state(&[]), id)
                .await
                .unwrap();
        }
        let threads = store.threads.lock().unwrap();
        assert!(!threads.is_empty());
        // The current-thread test runtime polls this task on the test thread.
        let executor = std::thread::current().id();
        assert!(threads.iter().all(|t| *t != executor));
    }

    #[tokio::test]
    async fn remove_refuses_enabled_module() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        let r = remove_module_data_logic(
            &pool,
            store.clone(),
            &state(&[ModuleId::Slack]),
            ModuleId::Slack,
        )
        .await;
        assert!(matches!(r, Err(CmdError::InvalidInput)));
    }

    #[tokio::test]
    async fn remove_slack_wipes_cache_and_tokens() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        for a in ["slack_user_token", "slack_cookie_d", "linear_api_key"] {
            store.set(a, "x").unwrap();
        }
        sqlx::query(
            "INSERT INTO slack_messages (conversation_id, ts, is_mention, is_unread, created_at)
             VALUES ('C1','1.0',0,0,'now')",
        )
        .execute(&pool)
        .await
        .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Slack)
            .await
            .unwrap();
        assert_eq!(store.get("slack_user_token").unwrap(), None);
        assert_eq!(store.get("slack_cookie_d").unwrap(), None);
        assert!(store.get("linear_api_key").unwrap().is_some());
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM slack_messages")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n.0, 0);
    }

    #[test]
    fn disabling_clickup_bumps_its_generation() {
        let c = AtomicU64::new(0);
        bump_clickup_generation(&[ModuleId::Github], &c);
        assert_eq!(c.load(Ordering::SeqCst), 0);
        bump_clickup_generation(&[ModuleId::Clickup], &c);
        assert_eq!(c.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn remove_clickup_wipes_its_pages_and_token_but_keeps_doc_entries() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store.set("clickup_token", "pk").unwrap();
        store.set("github_token", "ghp").unwrap();
        db::docs::insert_clickup_docs_source(&pool, "Handbook", "901/abc-1", "now")
            .await
            .unwrap();
        let id = db::docs::clickup_source_id("901/abc-1");
        db::docs::replace_docs(
            &pool,
            &id,
            &[db::docs::DocFile {
                path: "p1".into(),
                name: "Overview".into(),
                kind: "blob".into(),
                parent_path: "".into(),
                sha: "p1".into(),
                content: Some("# Hi".into()),
            }],
            "now",
            None,
            false,
        )
        .await
        .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Clickup)
            .await
            .unwrap();
        assert_eq!(store.get("clickup_token").unwrap(), None);
        assert!(store.get("github_token").unwrap().is_some());
        assert!(db::docs::list_docs(&pool, &id).await.unwrap().is_empty());
        assert_eq!(db::docs::list_docs_sources(&pool).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn remove_google_drive_wipes_exports_and_search_index_but_keeps_folders_and_sign_in() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store.set("google_refresh_token", "rt").unwrap();
        db::google::upsert_account(&pool, "default", None, &[], "now")
            .await
            .unwrap();
        db::docs::insert_gdrive_docs_source(&pool, "Handbook", "folder/abc", "default", "now")
            .await
            .unwrap();
        let id = db::docs::gdrive_source_id("folder/abc");
        db::docs::replace_docs(
            &pool,
            &id,
            &[db::docs::DocFile {
                path: "d1".into(),
                name: "Doc".into(),
                kind: "blob".into(),
                parent_path: "".into(),
                sha: "t".into(),
                content: Some("# Hi".into()),
            }],
            "now",
            None,
            false,
        )
        .await
        .unwrap();
        sqlx::query("INSERT INTO doc_chunks (source_id, path, title, heading_path, start_line, content) VALUES (?1, 'd1', 't', '', 1, 'c')")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        db::google_drive::replace_stamps(
            &pool,
            &id,
            &[db::google_drive::DriveStamp {
                file_id: "d1".into(),
                path: "d1".into(),
                modified_time: "t".into(),
                version: "1".into(),
                web_view_link: None,
            }],
        )
        .await
        .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::GoogleDrive)
            .await
            .unwrap();
        assert!(db::docs::list_docs(&pool, &id).await.unwrap().is_empty());
        assert!(db::google_drive::load_stamps(&pool, &id)
            .await
            .unwrap()
            .is_empty());
        let chunks: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM doc_chunks")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(chunks.0, 0);
        assert_eq!(db::docs::list_docs_sources(&pool).await.unwrap().len(), 1);
        assert!(store.get("google_refresh_token").unwrap().is_some());
    }

    #[tokio::test]
    async fn remove_bitbucket_wipes_cache_and_both_accounts() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        for a in ["bitbucket_token", "bitbucket_email", "github_token"] {
            store.set(a, "x").unwrap();
        }
        db::bitbucket::save_login(&pool, "me").await.unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Bitbucket)
            .await
            .unwrap();
        assert_eq!(store.get("bitbucket_token").unwrap(), None);
        assert_eq!(store.get("bitbucket_email").unwrap(), None);
        assert!(store.get("github_token").unwrap().is_some());
        assert_eq!(db::bitbucket::load_login(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn remove_gitlab_wipes_cache_host_and_token() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store
            .set(
                crate::commands::gitlab::GITLAB_TOKEN_ACCOUNT,
                "glpat-secret",
            )
            .unwrap();
        store.set("github_token", "x").unwrap();
        db::save_setting(&pool, "gitlab_host", "git.example.com")
            .await
            .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Gitlab)
            .await
            .unwrap();
        assert_eq!(db::gitlab::load_host(&pool).await.unwrap(), None);
        assert_eq!(
            store
                .get(crate::commands::gitlab::GITLAB_TOKEN_ACCOUNT)
                .unwrap(),
            None
        );
        assert!(store.get("github_token").unwrap().is_some());
    }

    #[tokio::test]
    async fn remove_llm_clears_settings_and_key() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        store.set("llm_api_key", "x").unwrap();
        store
            .set(crate::phone::push::KEY_ACCOUNT, "vapid-key")
            .unwrap();
        db::save_setting(&pool, "llm_base_url", "u").await.unwrap();
        db::save_setting(&pool, "llm_model", "m").await.unwrap();
        let now = "2026-12-30T09:00:00Z";
        let data_dir = tempfile::tempdir().unwrap();
        crate::assistant::knowledge::set_data_dir(&pool, data_dir.path().to_path_buf(), now)
            .await
            .unwrap();
        let stored_dir = crate::assistant::knowledge::data_dir(&pool)
            .await
            .unwrap()
            .unwrap();
        let knowledge_path = crate::assistant::knowledge::knowledge_dir(&stored_dir);
        let page_path = knowledge_path.join("keep.md");
        std::fs::write(&page_path, "# Keep").unwrap();
        let source_id =
            db::docs::local_source_id(&crate::local_docs::plain_path(&knowledge_path).unwrap());
        assert!(db::docs::load_docs_source(&pool, &source_id)
            .await
            .unwrap()
            .is_some());
        crate::assistant::store::save_triage(
            &pool,
            &[crate::assistant::store::TriageRow {
                item_key: "k1".into(),
                version: "v1".into(),
                priority: "today".into(),
                reason: "r".into(),
                suggested_action: "a".into(),
                model: "m".into(),
                created_at: now.into(),
            }],
        )
        .await
        .unwrap();
        crate::assistant::store::save_label(&pool, "k1", "v1", true, now)
            .await
            .unwrap();
        crate::assistant::store::add_reminder(&pool, "rem", now, now)
            .await
            .unwrap();
        crate::assistant::store::add_memory(&pool, "mem", now)
            .await
            .unwrap();
        crate::assistant::store::add_message(&pool, 1, "user", "hi", now)
            .await
            .unwrap();
        crate::assistant::channels::create(&pool, "Side", "Notes", now)
            .await
            .unwrap();
        crate::assistant::store::add_approval(&pool, "kind", "{}", "sum", now)
            .await
            .unwrap();
        crate::assistant::store::save_brief(&pool, "2026-12-30", "brief", true, now)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO assistant_projects (name, path, created_at)
             VALUES ('astryn', '/work/astryn', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_sessions (project_id, project_name, tool, prompt, status, started_at)
             VALUES (1, 'astryn', 'claude', 'fix bug', 'done', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        let phone_id =
            crate::phone::store::create(&pool, &crate::phone::store::hash("tok"), "Phone", now)
                .await
                .unwrap();
        crate::phone::store::set_push(&pool, phone_id, "https://push.example/1")
            .await
            .unwrap();
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::Llm)
            .await
            .unwrap();
        assert_eq!(store.get("llm_api_key").unwrap(), None);
        assert_eq!(store.get(crate::phone::push::KEY_ACCOUNT).unwrap(), None);
        assert_eq!(db::load_setting(&pool, "llm_base_url").await.unwrap(), None);
        assert_eq!(db::load_setting(&pool, "llm_model").await.unwrap(), None);
        assert_eq!(
            db::load_setting(&pool, crate::assistant::knowledge::DATA_DIR_KEY)
                .await
                .unwrap(),
            None
        );
        assert!(db::docs::load_docs_source(&pool, &source_id)
            .await
            .unwrap()
            .is_none());
        assert!(page_path.exists());
        for table in [
            "assistant_triage",
            "assistant_labels",
            "assistant_reminders",
            "assistant_memories",
            "assistant_messages",
            "assistant_channels",
            "assistant_approvals",
            "assistant_briefs",
            "assistant_projects",
            "assistant_sessions",
            "phone_sessions",
            "phone_push",
        ] {
            let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "{table} not emptied");
        }
    }

    #[tokio::test]
    async fn remove_local_tasks_only_when_off_and_wipes_everything() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        crate::local_tasks::db::ensure_seeded(&pool).await.unwrap();
        assert!(remove_module_data_logic(
            &pool,
            store.clone(),
            &state(&[ModuleId::LocalTasks]),
            ModuleId::LocalTasks
        )
        .await
        .is_err());
        remove_module_data_logic(&pool, store.clone(), &state(&[]), ModuleId::LocalTasks)
            .await
            .unwrap();
        let tree = crate::local_tasks::db::load_tree(&pool).await.unwrap();
        assert!(tree.spaces.is_empty() && tree.statuses.is_empty());
    }

    #[tokio::test]
    async fn remove_news_wipes_stories_and_articles() {
        let (_d, pool) = pool().await;
        let store = std::sync::Arc::new(FakeSecretStore::default());
        let story_id =
            sqlx::query("INSERT INTO news_stories (created_at) VALUES ('2027-01-01T00:00:00Z')")
                .execute(&pool)
                .await
                .unwrap()
                .last_insert_rowid();
        sqlx::query(
            "INSERT INTO news_articles (story_id, outlet, topic, title, url, published_ms)
             VALUES (?1, 'bbc', 'world', 'Headline', 'https://example.com/1', 1798761600000)",
        )
        .bind(story_id)
        .execute(&pool)
        .await
        .unwrap();
        remove_module_data_logic(&pool, store, &state(&[]), ModuleId::News)
            .await
            .unwrap();
        for table in ["news_articles", "news_stories"] {
            let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "{table} not emptied");
        }
    }
}
