mod assistant;
mod bitbucket;
mod clickup;
mod code_host;
mod commands;
mod db;
mod doc_search;
mod generators;
mod github;
mod gitlab;
mod google;
mod issue_ref;
mod jira;
mod linear;
mod link_preview;
mod local_docs;
mod local_llm;
mod local_tasks;
mod mcp;
mod modules;
mod phone;
mod secrets;
mod slack;
mod teams;
mod tray;
mod whatsapp;

use std::sync::Arc;
use tauri::Manager;

use commands::AppState;
use github::{GitHubClient, GitHubCredentialProvider, PatProvider};
use linear::{LinearClient, LinearCredentialProvider, PersonalKeyProvider};
use secrets::{KeyringSecretStore, SecretStore};
use slack::{PersonalTokenProvider, SlackClient, SlackCredentialProvider};
use teams::{GraphClient, KeychainTokenProvider, TeamsCredentialProvider};

const KEYCHAIN_SERVICE: &str = "com.orion.astryn";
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

    // `astryn --mcp [--port N]`: the stdio side of agent access (no window, no DB).
    if args.iter().any(|a| a == "--mcp") {
        let port = args
            .windows(2)
            .find(|w| w[0] == "--port")
            .and_then(|w| w[1].parse().ok())
            .unwrap_or(mcp::DEFAULT_PORT);
        mcp::shim::run(port);
        return;
    }

    let builder = tauri::Builder::default();
    // Astryn can be running with no window, so opening it again must bring that
    // one back: a second copy would sync into the same database. Development
    // builds skip this to run beside an installed Astryn.
    let builder = if cfg!(debug_assertions) {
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
            // A closed WhatsApp window is only hidden, so it keeps counting unread chats.
            tauri::WindowEvent::CloseRequested { api, .. }
                if window.label().starts_with(whatsapp::LABEL_PREFIX) =>
            {
                api.prevent_close();
                let _ = window.hide();
            }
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
            // DB lives in the app data dir (~/Library/Application Support/com.orion.astryn
            // on macOS), created by init_pool if missing. NOT ~/Documents: that folder is
            // TCC-protected on macOS, so a launchd/Finder-launched app is denied access and
            // SQLite fails with SQLITE_CANTOPEN. The DB is a re-syncable cache (no secrets).
            let data_dir = app
                .path()
                .app_data_dir()
                .expect("could not resolve app data dir");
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

            let store: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::new(KEYCHAIN_SERVICE));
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
            let gitlab = gitlab::GitlabState::new(gitlab::GlabCli::system());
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

            let mcp_settings = tauri::async_runtime::block_on(mcp::load_settings(&pool))
                .expect("failed to load agent access settings");
            app.manage(mcp::McpState::new(mcp_settings));
            app.manage(doc_search::engine::Engine::bge(
                doc_search::engine::resolve_model_dir(app.path().resource_dir().ok()),
            ));
            app.manage(local_llm::LocalLlm::qwen(&data_dir.join("models")));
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
                phone: phone::server::PhoneServer::default(),
                bitbucket,
                gitlab,
                google,
                jira,
            });

            app.manage(whatsapp::Unread::default());
            app.manage(tray::Tray::default());
            let state = app.state::<AppState>();
            let keep_running = tauri::async_runtime::block_on(tray::load_keep_running(&state.pool))
                .expect("failed to load the window setting");
            tray::apply(app.handle(), keep_running);
            if state.module_active(modules::ModuleId::Whatsapp) {
                let accounts = tauri::async_runtime::block_on(whatsapp::load_accounts(&state.pool))
                    .expect("failed to load WhatsApp accounts");
                whatsapp::start(app.handle(), &accounts);
            }

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move { mcp::start_on_launch(&handle).await });
            let phone_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                phone_handle
                    .state::<AppState>()
                    .phone
                    .apply(&phone_handle)
                    .await;
            });
            let push_handle = app.handle().clone();
            assistant::schedule::start(app.handle().clone(), move |_kind| {
                let app = push_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<AppState>();
                    state.phone.push_scheduled(&state.pool).await;
                });
            });

            // macOS: replace the default app menu with one that OMITS "Close
            // Window" so its Cmd+W accelerator doesn't fire before the webview.
            // The frontend binds Cmd/Ctrl+W to close the active tab instead.
            #[cfg(target_os = "macos")]
            install_macos_menu(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            commands::list_relations,
            commands::github::set_github_token,
            commands::github::clear_github_token,
            commands::github::get_github_status,
            commands::github::test_github_connection,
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
            commands::reports::get_llm_presets,
            commands::reports::get_report_sections,
            commands::reports::set_report_sections,
            commands::local_llm::get_local_model_status,
            commands::local_llm::download_local_model,
            commands::local_llm::cancel_local_model_download,
            commands::local_llm::remove_local_model,
            commands::assistant::assistant_status,
            commands::assistant::get_assistant_settings,
            commands::assistant::set_assistant_settings,
            commands::assistant::run_assistant_brief,
            commands::assistant::get_assistant_brief,
            commands::assistant::list_attention,
            commands::assistant::triage_now,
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
            commands::assistant::delete_assistant_memory,
            commands::assistant::list_assistant_reminders,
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
            commands::phone::get_phone_status,
            commands::phone::set_phone_access,
            commands::phone::start_phone_pairing,
            commands::phone::cancel_phone_pairing,
            commands::phone::list_phones,
            commands::phone::remove_phone,
            commands::phone::remove_all_phones,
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
            commands::local_tasks::list_local_relations,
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
            commands::gitlab::set_gitlab_host,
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
            commands::mcp::get_mcp_status,
            commands::mcp::set_mcp_access,
            commands::mcp::regenerate_mcp_token,
            commands::jira::set_jira_credentials,
            commands::jira::clear_jira_credentials,
            commands::jira::test_jira_connection,
            commands::jira::list_jira_projects,
            commands::jira::set_jira_projects,
            commands::jira::sync_jira,
            commands::jira::list_jira_tasks,
            commands::jira::list_jira_calendar,
            commands::jira::list_jira_unscheduled,
            commands::jira::list_jira_relations,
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
            commands::whatsapp::list_whatsapp_accounts,
            commands::whatsapp::add_whatsapp_account,
            commands::whatsapp::open_whatsapp_account,
            commands::whatsapp::remove_whatsapp_account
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
                let _ = tauri::async_runtime::block_on(tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    async {
                        tokio::join!(state.phone.stop(), assistant::engine::shut_down(&state));
                    },
                ));
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::wants_version;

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
}
