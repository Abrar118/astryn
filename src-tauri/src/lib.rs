mod agent_tools;
mod assistant;
mod bitbucket;
mod child_job;
mod clickup;
mod code_host;
mod commands;
mod crash;
mod db;
mod doc_search;
mod files;
mod generators;
mod github;
mod gitlab;
mod google;
mod issue_ref;
mod jira;
mod linear;
mod link_preview;
mod local_docs;
mod local_tasks;
mod modules;
mod news;
mod phone;
mod secrets;
mod slack;
mod teams;
mod tray;
mod web;

use std::sync::Arc;
use tauri::{Emitter, Manager};

use commands::AppState;
use github::{GitHubClient, GitHubCredentialProvider, PatProvider};
use linear::{LinearClient, LinearCredentialProvider, PersonalKeyProvider};
use secrets::{KeyringSecretStore, SecretStore};
use slack::{PersonalTokenProvider, SlackClient, SlackCredentialProvider};
use teams::{GraphClient, KeychainTokenProvider, TeamsCredentialProvider};

const KEYCHAIN_SERVICE: &str = "com.orion.astryn";

/// Set by `scripts/launch-check.mjs`: run on this data folder and a separate
/// keychain entry, beside any running copy.
pub(crate) fn check_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("ASTRYN_CHECK_DIR").map(Into::into)
}
const LINEAR_KEY_ACCOUNT: &str = "linear_api_key";
const GITHUB_TOKEN_ACCOUNT: &str = "github_token";
const SLACK_TOKEN_ACCOUNT: &str = "slack_user_token";
const SLACK_COOKIE_ACCOUNT: &str = "slack_cookie_d";

/// True when the process was invoked with a version flag (`astryn --version`).
/// Checked before the GUI starts so the version prints and the process exits
/// instead of opening a window.
fn wants_version(args: &[String]) -> bool {
    args.iter().any(|a| a == "--version" || a == "-V")
}

/// Build a macOS app menu mirroring the system default but WITHOUT the
/// "Close Window" item, so Cmd+W is left for the webview (which closes the
/// active tab). Keeps Quit and the Edit items so native shortcuts still work.
#[cfg(target_os = "macos")]
fn install_macos_menu(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, SubmenuBuilder};

    let app_menu = SubmenuBuilder::new(app, "Astryn")
        .about(None)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let edit_menu = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window_menu = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .separator()
        .fullscreen()
        .build()?;
    let menu = MenuBuilder::new(app)
        .items(&[&app_menu, &edit_menu, &window_menu])
        .build()?;
    app.set_menu(menu)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Answer `--version` before any Tauri/DB setup. (On Windows the release
    // binary has no console attached, so this prints only where one exists.)
    let args: Vec<String> = std::env::args().skip(1).collect();
    if wants_version(&args) {
        println!("astryn {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let builder = tauri::Builder::default();
    // Astryn can be running with no window, so opening it again must bring that
    // one back: a second copy would sync into the same database. Development
    // builds skip this to run beside an installed Astryn.
    let builder = if cfg!(debug_assertions) || check_dir().is_some() {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main(app)
        }))
    };
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                if tray::keep_running(window) {
                    api.prevent_close();
                }
            }
            // Hidden windows must not keep the app running after the main one is gone.
            tauri::WindowEvent::Destroyed if window.label() == "main" => {
                window.app_handle().exit(0);
            }
            _ => {}
        })
        .setup(|app| {
            files::mermaid::set_app(app.handle());
            // DB lives in the app data dir (~/Library/Application Support/com.orion.astryn
            // on macOS), created by init_pool if missing. NOT ~/Documents: that folder is
            // TCC-protected on macOS, so a launchd/Finder-launched app is denied access and
            // SQLite fails with SQLITE_CANTOPEN. The DB is a re-syncable cache (no secrets).
            let data_dir = check_dir().unwrap_or_else(|| {
                app.path()
                    .app_data_dir()
                    .expect("could not resolve app data dir")
            });
            let db_path = data_dir.join("astryn.db");
            let pool = tauri::async_runtime::block_on(db::init_pool(&db_path))
                .expect("failed to initialize database (directory or migrations)");
            tauri::async_runtime::block_on(db::issues::recover_pending_deletes(&pool))
                .expect("failed to recover pending issue deletions");
            tauri::async_runtime::block_on(assistant::store::fail_running(
                &pool,
                "Astryn closed while this was running. Check whether it happened.",
            ))
            .expect("failed to recover running assistant actions");
            tauri::async_runtime::block_on(assistant::sessions::mark_running_unknown(&pool))
                .expect("failed to recover running assistant sessions");
            let module_state = tauri::async_runtime::block_on(modules::load_state(&pool))
                .expect("failed to load module state");
            let disabled_screens =
                tauri::async_runtime::block_on(modules::screens::load_disabled(&pool))
                    .expect("failed to load screen state");

            let service = match check_dir() {
                Some(_) => format!("{KEYCHAIN_SERVICE}.check"),
                None => KEYCHAIN_SERVICE.to_string(),
            };
            let store: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::new(service));
            tauri::async_runtime::block_on(crash::check(&pool));
            let credentials: Arc<dyn LinearCredentialProvider> =
                Arc::new(PersonalKeyProvider::new(store.clone(), LINEAR_KEY_ACCOUNT));
            let linear = LinearClient::new().expect("failed to build Linear HTTP client");
            let github_credentials: Arc<dyn GitHubCredentialProvider> =
                Arc::new(PatProvider::new(store.clone(), GITHUB_TOKEN_ACCOUNT));
            let github = GitHubClient::new().expect("failed to build GitHub HTTP client");
            let slack_credentials: Arc<dyn SlackCredentialProvider> =
                Arc::new(PersonalTokenProvider::new(
                    store.clone(),
                    SLACK_TOKEN_ACCOUNT,
                    SLACK_COOKIE_ACCOUNT,
                ));
            let slack = SlackClient::new().expect("failed to build Slack HTTP client");
            let teams_credentials: Arc<dyn TeamsCredentialProvider> =
                Arc::new(KeychainTokenProvider::new(store.clone()));
            let teams = GraphClient::new().expect("failed to build Microsoft Graph HTTP client");
            let bitbucket = bitbucket::BitbucketState::new(
                Arc::new(bitbucket::ApiTokenProvider::new(
                    store.clone(),
                    commands::bitbucket::BITBUCKET_EMAIL_ACCOUNT,
                    commands::bitbucket::BITBUCKET_TOKEN_ACCOUNT,
                )),
                bitbucket::BitbucketClient::new().expect("failed to build Bitbucket HTTP client"),
            );
            let gitlab = gitlab::GitlabState::new(
                gitlab::GitlabClient::new().expect("failed to build GitLab HTTP client"),
            );
            let google = google::GoogleState::new(
                Arc::new(google::KeychainGoogleCredentials::new(store.clone())),
                google::client::GoogleApi::new().expect("failed to build Google HTTP client"),
                pool.clone(),
            );
            let jira = jira::JiraState::new(
                Arc::new(jira::KeychainTokenProvider::new(
                    store.clone(),
                    commands::jira::JIRA_TOKEN_ACCOUNT,
                )),
                jira::JiraClient::new().expect("failed to build Jira HTTP client"),
            );
            let clickup_credentials: Arc<dyn clickup::ClickUpCredentialProvider> =
                Arc::new(clickup::PersonalTokenProvider::new(
                    store.clone(),
                    commands::clickup::CLICKUP_TOKEN_ACCOUNT,
                ));
            let clickup =
                clickup::ClickUpClient::new().expect("failed to build ClickUp HTTP client");

            let doc_engine = doc_search::engine::Engine::bge(
                doc_search::engine::resolve_model_dir(app.path().resource_dir().ok()),
            );
            tauri::async_runtime::block_on(commands::doc_search::sync_docs_gpu_engine(
                &pool,
                &doc_engine,
            ));
            app.manage(doc_engine);
            let (trace_pool, trace_store) = (pool.clone(), store.clone());
            tauri::async_runtime::spawn(async move {
                assistant::trace::load(&trace_pool, &trace_store).await;
            });
            app.manage(AppState {
                pool,
                modules: std::sync::RwLock::new(module_state),
                screens: std::sync::RwLock::new(disabled_screens),
                secret_store: store,
                credentials,
                linear,
                workspace_lock: tokio::sync::Mutex::new(()),
                workspace_generation: std::sync::atomic::AtomicU64::new(0),
                rate_limited_until: std::sync::atomic::AtomicU64::new(0),
                link_preview_cache: tokio::sync::Mutex::new(
                    crate::link_preview::cache::PreviewCache::new(
                        128,
                        std::time::Duration::from_secs(600),
                    ),
                ),
                link_preview_inflight: std::sync::Mutex::new(std::collections::HashMap::new()),
                github_credentials,
                github,
                github_lock: tokio::sync::Mutex::new(()),
                github_generation: std::sync::atomic::AtomicU64::new(0),
                github_pending: tokio::sync::Mutex::new(None),
                slack_credentials,
                slack,
                slack_lock: tokio::sync::Mutex::new(()),
                slack_generation: std::sync::atomic::AtomicU64::new(0),
                teams_credentials,
                teams,
                teams_lock: tokio::sync::Mutex::new(()),
                teams_generation: std::sync::atomic::AtomicU64::new(0),
                teams_pending: tokio::sync::Mutex::new(None),
                clickup_credentials,
                clickup,
                clickup_lock: tokio::sync::Mutex::new(()),
                clickup_generation: std::sync::atomic::AtomicU64::new(0),
                llm_generation: std::sync::atomic::AtomicU64::new(0),
                assistant: assistant::engine::AssistantState::default(),
                model_server: assistant::server::ServerState::default(),
                news: news::refresh::NewsState::default(),
                phone: phone::server::PhoneServer::default(),
                bitbucket,
                gitlab,
                google,
                jira,
            });

            app.manage(tray::Tray::default());
            let state = app.state::<AppState>();
            let changed = app.handle().clone();
            state.model_server.set_on_change(move || {
                let _ = changed.emit(assistant::server::MODEL_SERVER_CHANGED_EVENT, ());
            });
            let keep_running = tauri::async_runtime::block_on(tray::load_keep_running(&state.pool))
                .expect("failed to load the window setting");
            tray::apply(app.handle(), keep_running);

            let cleanup_pool = state.pool.clone();
            let cleanup_store = state.secret_store.clone();
            let cleanup_data_dir = data_dir.clone();
            tauri::async_runtime::spawn(async move {
                cleanup_removed_features(&cleanup_pool, cleanup_store, &cleanup_data_dir).await;
            });
            let phone_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                phone_handle
                    .state::<AppState>()
                    .phone
                    .apply(&phone_handle)
                    .await;
            });
            let push_handle = app.handle().clone();
            assistant::schedule::start(app.handle().clone(), move |kind| {
                // Web Push wake-ups are strictly content-free (empty POST body);
                // desktop notifications already showed the full title/body.
                match kind {
                    assistant::schedule::ScheduledPush::Brief
                    | assistant::schedule::ScheduledPush::Reminder
                    | assistant::schedule::ScheduledPush::Notice { .. } => {}
                }
                let app = push_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    state.phone.push_scheduled(&state.pool).await;
                });
            });
            news::refresh::start(app.handle().clone());

            // macOS: replace the default app menu with one that OMITS "Close
            // Window" so its Cmd+W accelerator doesn't fire before the webview.
            // The frontend binds Cmd/Ctrl+W to close the active tab instead.
            #[cfg(target_os = "macos")]
            install_macos_menu(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crash::take_crash_note,
            commands::set_linear_key,
            commands::clear_linear_key,
            commands::get_connection_status,
            commands::test_linear_connection,
            commands::sync_issues,
            commands::list_calendar_issues,
            commands::list_unscheduled,
            commands::list_issues,
            commands::list_filter_options,
            commands::get_issue_detail,
            commands::load_linear_image,
            commands::fetch_link_preview,
            commands::update_issue,
            commands::create_issue,
            commands::list_users,
            commands::list_notifications,
            commands::list_labels,
            commands::list_cycles,
            commands::list_workflow_states,
            commands::delete_issue,
            commands::create_issue_relation,
            commands::create_attachment_link,
            commands::update_attachment,
            commands::delete_attachment,
            commands::upload_file,
            commands::get_me,
            commands::create_comment,
            commands::update_comment,
            commands::delete_comment,
            commands::add_reaction,
            commands::remove_reaction,
            commands::create_label,
            commands::github::set_github_token,
            commands::github::clear_github_token,
            commands::github::get_github_status,
            commands::github::test_github_connection,
            commands::github::get_github_client_id,
            commands::github::start_github_sign_in,
            commands::github::poll_github_sign_in,
            commands::github::cancel_github_sign_in,
            commands::github::sync_github_prs,
            commands::github::list_github_prs,
            commands::github::list_github_repositories,
            commands::github::set_github_repo_favorite,
            commands::github::get_github_pr_detail,
            commands::github::get_github_pr_diff,
            commands::github::get_github_contributions,
            commands::github::sync_github_contributions,
            commands::docs::sync_docs,
            commands::docs::list_docs_tree,
            commands::docs::get_doc_content,
            commands::docs::get_docs_status,
            commands::docs::list_docs_sources,
            commands::docs::add_docs_source,
            commands::docs::rename_docs_source,
            commands::docs::remove_docs_source,
            commands::docs::add_local_docs_source,
            commands::docs::get_doc_pdf,
            commands::docs::add_clickup_docs_source,
            commands::doc_search::search_docs,
            commands::doc_search::reindex_docs,
            commands::doc_search::resync_docs_source,
            commands::doc_search::choose_gpu_server,
            commands::doc_search::set_docs_gpu,
            commands::doc_search::clear_gpu_server,
            commands::doc_search::gpu_status,
            commands::doc_search::docs_index_status,
            commands::doc_search::get_semantic_search,
            commands::doc_search::set_semantic_search,
            commands::doc_links::list_doc_links,
            commands::doc_links::create_doc_link,
            commands::doc_links::update_doc_link,
            commands::doc_links::delete_doc_link,
            commands::clickup::set_clickup_token,
            commands::clickup::clear_clickup_token,
            commands::clickup::get_clickup_status,
            commands::clickup::test_clickup_connection,
            commands::slack::set_slack_credentials,
            commands::slack::clear_slack_token,
            commands::slack::get_slack_status,
            commands::slack::detect_slack_credentials,
            commands::slack::test_slack_connection,
            commands::slack::sync_slack_catchup,
            commands::slack::get_slack_catchup,
            commands::slack::get_slack_conversation_messages,
            commands::slack::slack_deep_link,
            commands::teams::start_teams_sign_in,
            commands::teams::poll_teams_sign_in,
            commands::teams::cancel_teams_sign_in,
            commands::teams::clear_teams_account,
            commands::teams::get_teams_status,
            commands::teams::test_teams_connection,
            commands::teams::sync_teams_catchup,
            commands::teams::get_teams_catchup,
            commands::teams::get_teams_chat_messages,
            commands::teams::teams_open_link,
            commands::modules::list_modules,
            commands::modules::set_enabled_modules,
            commands::modules::set_disabled_screens,
            commands::modules::remove_module_data,
            commands::reports::get_llm_config,
            commands::reports::set_llm_config,
            commands::reports::clear_llm_config,
            commands::reports::test_llm_connection,
            commands::reports::generate_report,
            commands::reports::cancel_report,
            commands::reports::get_report_sections,
            commands::reports::set_report_sections,
            commands::files::list_file_folders,
            commands::files::add_file_folder,
            commands::files::remove_file_folder,
            commands::files::list_files,
            commands::files::read_file_text,
            commands::files::read_file_pdf,
            commands::files::file_fingerprint,
            commands::files::save_file_text,
            commands::files::list_file_edits,
            commands::files::accept_file_edits,
            commands::files::undo_file_edits,
            commands::files::list_file_notes,
            commands::files::add_file_note,
            commands::files::set_file_note_done,
            commands::files::delete_file_note,
            commands::files::build_latex,
            commands::files::read_file_image,
            commands::files::preview_file,
            commands::files::tools_status,
            commands::files::build_tools_image,
            commands::files::mermaid_rendered,
            commands::files::get_web_tools,
            commands::files::set_web_tools,
            commands::assistant::assistant_status,
            commands::assistant::get_remote_model,
            commands::assistant::set_remote_model_on,
            commands::assistant::pair_remote_model,
            commands::assistant::forget_remote_model,
            commands::assistant::get_assistant_settings,
            commands::assistant::set_assistant_settings,
            commands::assistant::run_assistant_brief,
            commands::assistant::get_assistant_brief,
            commands::assistant::list_attention,
            commands::assistant::triage_now,
            commands::assistant::get_langfuse_settings,
            commands::assistant::set_langfuse_settings,
            commands::assistant::send_langfuse_test_trace,
            commands::assistant::remove_langfuse_keys,
            commands::assistant::label_attention,
            commands::assistant::get_label_stats,
            commands::assistant::assistant_send,
            commands::assistant::assistant_cancel,
            commands::assistant::assistant_history,
            commands::assistant::assistant_clear_history,
            commands::assistant::list_assistant_channels,
            commands::assistant::create_assistant_channel,
            commands::assistant::update_assistant_channel,
            commands::assistant::delete_assistant_channel,
            commands::assistant::mark_assistant_channel_read,
            commands::assistant::list_assistant_memories,
            commands::assistant::get_knowledge_status,
            commands::assistant::choose_knowledge_folder,
            commands::assistant::clear_knowledge_folder,
            commands::assistant::delete_assistant_memory,
            commands::assistant::list_assistant_reminders,
            commands::assistant::list_done_assistant_reminders,
            commands::assistant::reopen_assistant_reminder,
            commands::assistant::add_assistant_reminder,
            commands::assistant::complete_assistant_reminder,
            commands::assistant::delete_assistant_reminder,
            commands::assistant::list_assistant_approvals,
            commands::assistant::approve_assistant_action,
            commands::assistant::reject_assistant_action,
            commands::assistant::list_assistant_projects,
            commands::assistant::add_assistant_project,
            commands::assistant::remove_assistant_project,
            commands::assistant::list_assistant_sessions,
            commands::assistant::model_server_status,
            commands::assistant::start_model_server,
            commands::assistant::stop_model_server,
            commands::assistant::choose_llama_server,
            commands::assistant::choose_models_file,
            commands::assistant::choose_models_folder,
            commands::assistant::clear_llama_server,
            commands::assistant::set_model_server_autostart,
            commands::assistant::load_server_model,
            commands::assistant::unload_server_model,
            commands::assistant::set_assistant_model,
            commands::phone::get_phone_status,
            commands::phone::set_phone_access,
            commands::phone::start_phone_pairing,
            commands::phone::cancel_phone_pairing,
            commands::phone::list_phones,
            commands::phone::remove_phone,
            commands::phone::remove_all_phones,
            commands::phone::get_tailscale_status,
            commands::phone::set_tailscale_serve,
            commands::local_tasks::list_local_tree,
            commands::local_tasks::create_local_space,
            commands::local_tasks::rename_local_space,
            commands::local_tasks::delete_local_space,
            commands::local_tasks::create_local_list,
            commands::local_tasks::update_local_list,
            commands::local_tasks::delete_local_list,
            commands::local_tasks::set_local_statuses,
            commands::local_tasks::create_local_sprint,
            commands::local_tasks::update_local_sprint,
            commands::local_tasks::delete_local_sprint,
            commands::local_tasks::create_local_label,
            commands::local_tasks::delete_local_label,
            commands::local_tasks::list_local_tasks,
            commands::local_tasks::list_local_calendar,
            commands::local_tasks::list_local_unscheduled,
            commands::local_tasks::list_local_filter_options,
            commands::local_tasks::list_local_statuses,
            commands::local_tasks::get_local_task_detail,
            commands::local_tasks::create_local_task,
            commands::local_tasks::update_local_task,
            commands::local_tasks::delete_local_task,
            commands::local_tasks::add_local_checklist_item,
            commands::local_tasks::update_local_checklist_item,
            commands::local_tasks::delete_local_checklist_item,
            commands::local_tasks::add_local_comment,
            commands::local_tasks::update_local_comment,
            commands::local_tasks::delete_local_comment,
            commands::local_tasks::add_local_attachment,
            commands::local_tasks::delete_local_attachment,
            commands::local_tasks::create_local_relation,
            commands::local_tasks::delete_local_relation,
            commands::local_tasks::ensure_local_tasks_backup,
            commands::local_tasks::export_local_tasks_backup,
            commands::local_tasks::restore_local_tasks_backup,
            commands::local_tasks::import_linear_to_local,
            commands::bitbucket::set_bitbucket_credentials,
            commands::bitbucket::clear_bitbucket_credentials,
            commands::bitbucket::get_bitbucket_status,
            commands::bitbucket::test_bitbucket_connection,
            commands::bitbucket::sync_bitbucket_prs,
            commands::bitbucket::list_bitbucket_prs,
            commands::bitbucket::set_bitbucket_repo_favorite,
            commands::bitbucket::list_bitbucket_repositories,
            commands::bitbucket::get_bitbucket_pr_detail,
            commands::bitbucket::get_bitbucket_pr_diff,
            commands::gitlab::get_gitlab_status,
            commands::gitlab::set_gitlab_connection,
            commands::gitlab::clear_gitlab_connection,
            commands::gitlab::sync_gitlab_mrs,
            commands::gitlab::list_gitlab_mrs,
            commands::gitlab::set_gitlab_repo_favorite,
            commands::gitlab::list_gitlab_repositories,
            commands::gitlab::get_gitlab_mr_detail,
            commands::gitlab::get_gitlab_mr_diff,
            commands::google::get_google_status,
            commands::google::set_google_client,
            commands::google::google_sign_in,
            commands::google::cancel_google_sign_in,
            commands::google::google_sign_out,
            commands::google::set_google_account_service,
            commands::google::list_google_calendars,
            commands::google::set_google_calendars,
            commands::google::sync_google_calendar,
            commands::google::list_google_events,
            commands::google_tasks::sync_google_tasks,
            commands::google_tasks::list_google_tasks,
            commands::google_tasks::list_google_tasks_calendar,
            commands::google_tasks::list_google_tasks_unscheduled,
            commands::google_tasks::list_google_tasks_filter_options,
            commands::google_tasks::list_google_tasks_statuses,
            commands::google_tasks::get_google_task_detail,
            commands::google_tasks::create_google_task,
            commands::google_tasks::update_google_task,
            commands::google_tasks::delete_google_task,
            commands::jira::get_jira_status,
            tray::get_keep_running,
            tray::set_keep_running,
            commands::jira::set_jira_credentials,
            commands::jira::clear_jira_credentials,
            commands::jira::test_jira_connection,
            commands::jira::list_jira_projects,
            commands::jira::set_jira_projects,
            commands::jira::sync_jira,
            commands::jira::list_jira_tasks,
            commands::jira::list_jira_calendar,
            commands::jira::list_jira_unscheduled,
            commands::jira::list_jira_filter_options,
            commands::jira::list_jira_statuses,
            commands::jira::list_jira_users,
            commands::jira::get_jira_me,
            commands::jira::get_jira_issue_detail,
            commands::google_drive::list_google_drive_folders,
            commands::google_drive::add_gdrive_docs_source,
            commands::google_drive::get_gdrive_doc_link,
            commands::google_chat::sync_google_chat,
            commands::google_chat::get_google_chat_catchup,
            commands::google_chat::get_google_chat_messages,
            commands::google_chat::google_chat_open_link,
            commands::gmail::sync_gmail,
            commands::gmail::list_gmail_inbox,
            commands::gmail::get_gmail_thread,
            commands::gmail::list_unanswered_mail,
            commands::gmail::gmail_open_link,
            commands::mail_sort::get_mail_sort,
            commands::mail_sort::set_mail_sort,
            commands::mail_sort::preview_mail_sort,
            commands::mail_sort::set_mail_sort_sender,
            commands::mail_sort::apply_mail_sort,
            commands::jira::get_jira_boards,
            commands::jira::set_jira_board,
            commands::news::list_news,
            commands::news::get_news_story,
            commands::news::set_news_saved,
            commands::news::refresh_news,
            commands::news::news_status,
            commands::news::news_image,
            commands::news::summarise_news_story
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application");
    app.run(|app, event| {
        match event {
            // macOS: clicking the Dock icon brings a hidden window back.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => {
                tray::show_main(app);
            }
            tauri::RunEvent::Exit => {
                let state = app.state::<AppState>();
                let doc_engine = app
                    .state::<Arc<doc_search::engine::Engine>>()
                    .inner()
                    .clone();
                let _ = tauri::async_runtime::block_on(tokio::time::timeout(
                    std::time::Duration::from_secs(12),
                    async {
                        tokio::join!(
                            state.phone.stop(),
                            async {
                                assistant::engine::shut_down(&state).await;
                                state.model_server.stop_at_exit().await;
                            },
                            async {
                                let _ =
                                    tokio::task::spawn_blocking(move || doc_engine.unload()).await;
                            }
                        );
                    },
                ));
            }
            _ => {}
        }
    });
}

/// One-time best-effort cleanup of data left behind by the removed MCP server,
/// cloud AI providers, downloaded local model, and WhatsApp logins. Errors are
/// logged without secrets and ignored.
async fn cleanup_removed_features(
    pool: &sqlx::SqlitePool,
    store: Arc<dyn SecretStore>,
    data_dir: &std::path::Path,
) {
    const OLD_MCP_TOKEN_ACCOUNT: &str = "mcp_token";
    const OLD_MODEL_DIR: &str = "qwen2.5-1.5b-instruct-q4_k_m";
    const OLD_MODEL_FILES: [&str; 4] = [
        "tokenizer.json",
        "tokenizer.json.part",
        "qwen2.5-1.5b-instruct-q4_k_m.gguf",
        "qwen2.5-1.5b-instruct-q4_k_m.gguf.part",
    ];

    let mcp_store = store.clone();
    let mcp_tok =
        tokio::task::spawn_blocking(move || mcp_store.delete(OLD_MCP_TOKEN_ACCOUNT)).await;
    if !matches!(mcp_tok, Ok(Ok(()))) {
        eprintln!("cleanup: could not remove legacy mcp_token");
    }

    if sqlx::query(
        "DELETE FROM settings WHERE key IN ('mcp_enabled', 'mcp_read_write', 'mcp_chat', 'mcp_mail', 'whatsapp_accounts')",
    )
    .execute(pool)
    .await
    .is_err()
    {
        eprintln!("cleanup: could not remove legacy settings");
    }

    match (
        db::load_setting(pool, commands::reports::LLM_PROVIDER_KEY).await,
        db::load_setting(pool, commands::reports::LLM_BASE_URL_KEY).await,
    ) {
        (Ok(provider), Ok(base_url)) => {
            let is_llamacpp = provider.as_deref() == Some(commands::reports::LLAMACPP_PROVIDER);
            if !is_llamacpp && (provider.is_some() || base_url.is_some()) {
                if sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2, ?3)")
                    .bind(commands::reports::LLM_PROVIDER_KEY)
                    .bind(commands::reports::LLM_BASE_URL_KEY)
                    .bind(commands::reports::LLM_MODEL_KEY)
                    .execute(pool)
                    .await
                    .is_err()
                {
                    eprintln!("cleanup: could not remove legacy llm settings");
                }
                let llm_store = store.clone();
                let res = tokio::task::spawn_blocking(move || {
                    llm_store.delete(commands::LLM_API_KEY_ACCOUNT)
                })
                .await;
                if !matches!(res, Ok(Ok(()))) {
                    eprintln!("cleanup: could not remove legacy llm_api_key");
                }
            }
        }
        _ => eprintln!("cleanup: could not read legacy llm settings"),
    }

    let model_dir = data_dir.join("models").join(OLD_MODEL_DIR);
    let _ = tokio::task::spawn_blocking(move || {
        if !std::fs::symlink_metadata(&model_dir).is_ok_and(|m| m.is_dir()) {
            return;
        }
        for name in OLD_MODEL_FILES {
            let path = model_dir.join(name);
            if let Err(e) = std::fs::remove_file(&path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("cleanup: could not remove legacy model file {name}");
                }
            }
        }
        let _ = std::fs::remove_dir(&model_dir);
    })
    .await;

    let whatsapp_dir = data_dir.join("whatsapp");
    let _ = tokio::task::spawn_blocking(move || {
        if let Err(e) = std::fs::remove_dir_all(&whatsapp_dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("cleanup: could not remove legacy WhatsApp data");
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn detects_version_flags_anywhere_in_the_args() {
        assert!(wants_version(&args(&["--version"])));
        assert!(wants_version(&args(&["-V"])));
        assert!(wants_version(&args(&["--other", "--version"])));
    }

    #[test]
    fn ignores_no_args_and_lookalikes() {
        assert!(!wants_version(&args(&[])));
        assert!(!wants_version(&args(&["-v"]))); // lowercase is not the version flag
        assert!(!wants_version(&args(&[
            "--versions",
            "version",
            "--version=1"
        ])));
    }

    #[test]
    fn crate_version_matches_the_bundle_version() {
        // `--version` reports CARGO_PKG_VERSION, while the installed bundle takes
        // its version from tauri.conf.json. A half-finished release bump would
        // make the two disagree, so pin them together here.
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        assert_eq!(conf["version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    }

    #[tokio::test]
    async fn cleanup_keeps_llamacpp_config_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn.db")).await.unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());

        db::save_setting(&pool, "llm_provider", "llamacpp")
            .await
            .unwrap();
        db::save_setting(&pool, "llm_base_url", "http://127.0.0.1:8080")
            .await
            .unwrap();
        db::save_setting(&pool, "llm_model", "qwen4-35b-a3b")
            .await
            .unwrap();
        store.set("llm_api_key", "local-key").unwrap();

        cleanup_removed_features(&pool, store.clone(), dir.path()).await;

        assert_eq!(
            db::load_setting(&pool, "llm_provider")
                .await
                .unwrap()
                .as_deref(),
            Some("llamacpp")
        );
        assert_eq!(
            db::load_setting(&pool, "llm_base_url")
                .await
                .unwrap()
                .as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            db::load_setting(&pool, "llm_model")
                .await
                .unwrap()
                .as_deref(),
            Some("qwen4-35b-a3b")
        );
        assert_eq!(
            store.get("llm_api_key").unwrap().as_deref(),
            Some("local-key")
        );
    }

    #[tokio::test]
    async fn cleanup_removes_cloud_config_key_mcp_entries_and_old_model() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn.db")).await.unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());

        for (k, v) in [
            ("mcp_enabled", "true"),
            ("mcp_read_write", "true"),
            ("mcp_chat", "true"),
            ("mcp_mail", "true"),
            ("whatsapp_accounts", r#"[{"id":"abc","name":"Personal"}]"#),
            ("llm_provider", "openai"),
            ("llm_base_url", "https://api.openai.com/v1"),
            ("llm_model", "gpt-4o-mini"),
        ] {
            db::save_setting(&pool, k, v).await.unwrap();
        }
        store.set("mcp_token", "tok").unwrap();
        store.set("llm_api_key", "sk-cloud").unwrap();

        let old_dir = dir
            .path()
            .join("models")
            .join("qwen2.5-1.5b-instruct-q4_k_m");
        std::fs::create_dir_all(&old_dir).unwrap();
        for name in [
            "tokenizer.json",
            "tokenizer.json.part",
            "qwen2.5-1.5b-instruct-q4_k_m.gguf",
            "qwen2.5-1.5b-instruct-q4_k_m.gguf.part",
        ] {
            std::fs::write(old_dir.join(name), b"x").unwrap();
        }

        let whatsapp_dir = dir.path().join("whatsapp");
        std::fs::create_dir_all(whatsapp_dir.join("abc")).unwrap();
        std::fs::write(whatsapp_dir.join("abc").join("file"), b"wa").unwrap();
        let sibling_file = dir.path().join("keep.txt");
        std::fs::write(&sibling_file, b"keep").unwrap();

        cleanup_removed_features(&pool, store.clone(), dir.path()).await;

        for k in [
            "mcp_enabled",
            "mcp_read_write",
            "mcp_chat",
            "mcp_mail",
            "whatsapp_accounts",
            "llm_provider",
            "llm_base_url",
            "llm_model",
        ] {
            assert_eq!(db::load_setting(&pool, k).await.unwrap(), None, "{k}");
        }
        assert_eq!(store.get("mcp_token").unwrap(), None);
        assert_eq!(store.get("llm_api_key").unwrap(), None);
        assert!(!old_dir.exists());
        assert!(!whatsapp_dir.exists());
        assert!(sibling_file.is_file());

        // Missing provider with a base URL is also removed.
        db::save_setting(&pool, "llm_base_url", "https://api.openai.com/v1")
            .await
            .unwrap();
        db::save_setting(&pool, "llm_model", "gpt-4o-mini")
            .await
            .unwrap();
        store.set("llm_api_key", "sk-legacy").unwrap();
        cleanup_removed_features(&pool, store.clone(), dir.path()).await;
        assert_eq!(db::load_setting(&pool, "llm_base_url").await.unwrap(), None);
        assert_eq!(db::load_setting(&pool, "llm_model").await.unwrap(), None);
        assert_eq!(store.get("llm_api_key").unwrap(), None);
    }

    #[tokio::test]
    async fn cleanup_leaves_docs_model_folder_and_extra_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn.db")).await.unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());

        let docs_dir = dir.path().join("models").join("bge-base-en-v1.5");
        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::write(docs_dir.join("tokenizer.json"), b"bge").unwrap();
        std::fs::write(docs_dir.join("model.safetensors"), b"weights").unwrap();

        let old_dir = dir
            .path()
            .join("models")
            .join("qwen2.5-1.5b-instruct-q4_k_m");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("tokenizer.json"), b"old").unwrap();
        std::fs::write(old_dir.join("keep.txt"), b"user").unwrap();

        cleanup_removed_features(&pool, store, dir.path()).await;

        assert!(docs_dir.join("tokenizer.json").is_file());
        assert!(docs_dir.join("model.safetensors").is_file());
        assert!(!old_dir.join("tokenizer.json").exists());
        assert!(old_dir.join("keep.txt").is_file());
        assert!(old_dir.is_dir());
    }
}
