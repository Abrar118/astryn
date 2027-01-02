//! Module manifest: which integrations exist, what capabilities they provide,
//! and the rules deciding whether an enabled module is actually active.

pub mod screens;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::db;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleId {
    Linear,
    Github,
    Slack,
    Llm,
    Docs,
    Reports,
    News,
    LinkPreviews,
    LocalTasks,
    Bitbucket,
    Clickup,
    Teams,
    Gitlab,
    GoogleCalendar,
    GoogleTasks,
    Jira,
    GoogleDrive,
    GoogleChat,
    Gmail,
    GoogleClassroom,
    Files,
}

impl ModuleId {
    /// Modules that existed before the module system; an upgraded install that
    /// predates it gets exactly these turned on (never a later, unconfigured one).
    const LEGACY: [ModuleId; 7] = [
        ModuleId::Linear,
        ModuleId::Github,
        ModuleId::Slack,
        ModuleId::Llm,
        ModuleId::Docs,
        ModuleId::Reports,
        ModuleId::LinkPreviews,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    Tracker,
    Notifications,
    CodeHost,
    DocsSource,
    Chat,
    Llm,
    Calendar,
    Mail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleKind {
    Provider,
    Feature,
}

#[derive(Debug)]
pub struct ModuleSpec {
    pub id: ModuleId,
    pub kind: ModuleKind,
    pub provides: &'static [Capability],
    pub requires: &'static [Capability],
    pub optional: &'static [Capability],
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleState {
    pub enabled: BTreeSet<ModuleId>,
    pub onboarded: bool,
}

use Capability as C;
use ModuleKind as K;

static MANIFEST: [ModuleSpec; 21] = [
    ModuleSpec {
        id: ModuleId::Linear,
        kind: K::Provider,
        provides: &[C::Tracker, C::Notifications],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Github,
        kind: K::Provider,
        provides: &[C::CodeHost, C::DocsSource],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Slack,
        kind: K::Provider,
        provides: &[C::Chat],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Llm,
        kind: K::Provider,
        provides: &[C::Llm],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Docs,
        kind: K::Feature,
        provides: &[],
        // Local folders need no provider; GitHub adds repository sources.
        requires: &[],
        optional: &[C::DocsSource],
    },
    ModuleSpec {
        id: ModuleId::Reports,
        kind: K::Feature,
        provides: &[],
        requires: &[C::Tracker],
        optional: &[C::CodeHost, C::Llm],
    },
    ModuleSpec {
        id: ModuleId::News,
        kind: K::Feature,
        provides: &[],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::LinkPreviews,
        kind: K::Feature,
        provides: &[],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Bitbucket,
        kind: K::Provider,
        provides: &[C::CodeHost],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Clickup,
        kind: K::Provider,
        provides: &[C::DocsSource],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Teams,
        kind: K::Provider,
        provides: &[C::Chat],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Gitlab,
        kind: K::Provider,
        provides: &[C::CodeHost],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::GoogleCalendar,
        kind: K::Provider,
        provides: &[C::Calendar],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::GoogleTasks,
        kind: K::Provider,
        provides: &[C::Tracker],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Jira,
        kind: K::Provider,
        provides: &[C::Tracker],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::GoogleChat,
        kind: K::Provider,
        provides: &[C::Chat],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::GoogleDrive,
        kind: K::Provider,
        provides: &[C::DocsSource],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Gmail,
        kind: K::Provider,
        provides: &[C::Mail],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::GoogleClassroom,
        kind: K::Provider,
        provides: &[],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::LocalTasks,
        kind: K::Provider,
        provides: &[C::Tracker],
        requires: &[],
        optional: &[],
    },
    ModuleSpec {
        id: ModuleId::Files,
        kind: K::Feature,
        provides: &[],
        requires: &[],
        optional: &[C::Llm],
    },
];

/// Every module, in display order (the manifest's order).
pub fn all_ids() -> impl Iterator<Item = ModuleId> {
    MANIFEST.iter().map(|s| s.id)
}

pub fn spec(id: ModuleId) -> &'static ModuleSpec {
    MANIFEST
        .iter()
        .find(|s| s.id == id)
        .expect("every ModuleId has a manifest entry")
}

/// True when any enabled provider module supplies `cap`.
pub fn has_capability(cap: Capability, enabled: &BTreeSet<ModuleId>) -> bool {
    enabled.iter().any(|&id| {
        let s = spec(id);
        s.kind == ModuleKind::Provider && s.provides.contains(&cap)
    })
}

/// Required capabilities of `id` that no enabled provider supplies.
pub fn missing_capabilities(id: ModuleId, enabled: &BTreeSet<ModuleId>) -> Vec<Capability> {
    spec(id)
        .requires
        .iter()
        .copied()
        .filter(|&c| !has_capability(c, enabled))
        .collect()
}

/// Enabled and with every required capability available.
pub fn is_active(id: ModuleId, enabled: &BTreeSet<ModuleId>) -> bool {
    enabled.contains(&id) && missing_capabilities(id, enabled).is_empty()
}

const ENABLED_KEY: &str = "modules_enabled";
const ONBOARDED_KEY: &str = "modules_onboarded";

fn all_enabled() -> BTreeSet<ModuleId> {
    ModuleId::LEGACY.into_iter().collect()
}

/// Load persisted module state. A missing `modules_enabled` key means either a
/// fresh install (empty, not onboarded, nothing persisted) or an install that
/// predates modules (identified by a stored Linear viewer id): enable
/// everything once and persist it. Malformed JSON falls back to everything on.
pub async fn load_state(pool: &SqlitePool) -> Result<ModuleState, sqlx::Error> {
    let onboarded_flag = db::load_setting(pool, ONBOARDED_KEY).await?.as_deref() == Some("true");
    match db::load_setting(pool, ENABLED_KEY).await? {
        Some(raw) => match serde_json::from_str::<Vec<String>>(&raw) {
            Ok(ids) => {
                let enabled = ids
                    .iter()
                    .filter_map(|s| {
                        serde_json::from_value::<ModuleId>(serde_json::Value::String(s.clone()))
                            .ok()
                    })
                    .collect();
                Ok(ModuleState {
                    enabled,
                    onboarded: onboarded_flag,
                })
            }
            Err(_) => Ok(ModuleState {
                enabled: all_enabled(),
                onboarded: true,
            }),
        },
        None => {
            let existing = db::load_setting(pool, "linear_viewer_id").await?.is_some()
                || db::load_setting(pool, "github_login").await?.is_some()
                || sqlx::query_scalar::<_, i64>(
                    "SELECT (EXISTS(SELECT 1 FROM issues) OR EXISTS(SELECT 1 FROM slack_messages))",
                )
                .fetch_one(pool)
                .await?
                    != 0;
            if existing {
                let state = ModuleState {
                    enabled: all_enabled(),
                    onboarded: true,
                };
                save_state(pool, &state).await?;
                Ok(state)
            } else {
                Ok(ModuleState {
                    enabled: BTreeSet::new(),
                    onboarded: false,
                })
            }
        }
    }
}

pub async fn save_state(pool: &SqlitePool, state: &ModuleState) -> Result<(), sqlx::Error> {
    let json = serde_json::to_string(&state.enabled).expect("module ids serialize");
    let mut tx = pool.begin().await?;
    for (k, v) in [
        (ENABLED_KEY, json.as_str()),
        (
            ONBOARDED_KEY,
            if state.onboarded { "true" } else { "false" },
        ),
    ] {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Management and provider-status commands that are always callable.
#[cfg(test)]
pub const CORE_COMMANDS: &[&str] = &[
    "list_modules",
    "take_crash_note",
    "set_enabled_modules",
    "set_disabled_screens",
    "remove_module_data",
    "get_connection_status",
    "get_github_status",
    "get_slack_status",
    "get_teams_status",
    "get_llm_config",
    "get_docs_status",
    "get_bitbucket_status",
    "get_clickup_status",
    // Shared Google account: guarded by `google::require_google` (any enabled
    // Google module), since no single module owns the sign-in.
    "get_google_status",
    "set_google_client",
    "google_sign_in",
    "cancel_google_sign_in",
    "google_sign_out",
    "set_google_account_service",
    "get_jira_status",
    "get_keep_running",
    "set_keep_running",
];

/// The module that owns a registered Tauri command, if it is not core.
#[cfg(test)]
pub fn command_owner(name: &str) -> Option<ModuleId> {
    match name {
        "set_linear_key"
        | "clear_linear_key"
        | "test_linear_connection"
        | "sync_issues"
        | "list_calendar_issues"
        | "list_unscheduled"
        | "list_issues"
        | "list_filter_options"
        | "get_issue_detail"
        | "load_linear_image"
        | "update_issue"
        | "create_issue"
        | "list_users"
        | "list_notifications"
        | "list_labels"
        | "list_cycles"
        | "list_workflow_states"
        | "delete_issue"
        | "create_issue_relation"
        | "create_attachment_link"
        | "update_attachment"
        | "delete_attachment"
        | "upload_file"
        | "get_me"
        | "create_comment"
        | "update_comment"
        | "delete_comment"
        | "add_reaction"
        | "remove_reaction"
        | "create_label" => Some(ModuleId::Linear),
        "fetch_link_preview" => Some(ModuleId::LinkPreviews),
        "sync_github_prs"
        | "list_github_prs"
        | "set_github_repo_favorite"
        | "list_github_repositories"
        | "get_github_pr_detail"
        | "get_github_pr_diff"
        | "get_github_contributions"
        | "sync_github_contributions"
        | "set_github_token"
        | "clear_github_token"
        | "test_github_connection"
        | "get_github_client_id"
        | "start_github_sign_in"
        | "poll_github_sign_in"
        | "cancel_github_sign_in" => Some(ModuleId::Github),
        "set_slack_credentials"
        | "clear_slack_token"
        | "detect_slack_credentials"
        | "sync_slack_catchup"
        | "test_slack_connection"
        | "get_slack_catchup"
        | "get_slack_conversation_messages"
        | "slack_deep_link" => Some(ModuleId::Slack),
        "start_teams_sign_in"
        | "poll_teams_sign_in"
        | "cancel_teams_sign_in"
        | "clear_teams_account"
        | "test_teams_connection"
        | "sync_teams_catchup"
        | "get_teams_catchup"
        | "get_teams_chat_messages"
        | "teams_open_link" => Some(ModuleId::Teams),
        "sync_docs"
        | "list_docs_sources"
        | "add_docs_source"
        | "rename_docs_source"
        | "remove_docs_source"
        | "list_docs_tree"
        | "get_doc_content"
        | "add_local_docs_source"
        | "get_doc_pdf"
        | "add_clickup_docs_source"
        | "add_gdrive_docs_source"
        | "get_gdrive_doc_link"
        | "search_docs"
        | "reindex_docs"
        | "resync_docs_source"
        | "choose_gpu_server"
        | "set_docs_gpu"
        | "clear_gpu_server"
        | "gpu_status"
        | "docs_index_status"
        | "get_semantic_search"
        | "set_semantic_search"
        | "list_doc_links"
        | "create_doc_link"
        | "update_doc_link"
        | "delete_doc_link" => Some(ModuleId::Docs),
        "set_clickup_token" | "clear_clickup_token" | "test_clickup_connection" => {
            Some(ModuleId::Clickup)
        }
        "set_llm_config"
        | "clear_llm_config"
        | "test_llm_connection"
        | "assistant_status"
        | "get_assistant_settings"
        | "set_assistant_settings"
        | "run_assistant_brief"
        | "get_assistant_brief"
        | "list_attention"
        | "triage_now"
        | "get_langfuse_settings"
        | "set_langfuse_settings"
        | "send_langfuse_test_trace"
        | "remove_langfuse_keys"
        | "label_attention"
        | "get_label_stats"
        | "assistant_send"
        | "assistant_cancel"
        | "assistant_history"
        | "assistant_clear_history"
        | "list_assistant_channels"
        | "create_assistant_channel"
        | "update_assistant_channel"
        | "delete_assistant_channel"
        | "mark_assistant_channel_read"
        | "list_assistant_memories"
        | "get_knowledge_status"
        | "choose_knowledge_folder"
        | "clear_knowledge_folder"
        | "delete_assistant_memory"
        | "list_assistant_reminders"
        | "list_done_assistant_reminders"
        | "reopen_assistant_reminder"
        | "get_remote_model"
        | "set_remote_model_on"
        | "pair_remote_model"
        | "forget_remote_model"
        | "add_assistant_reminder"
        | "complete_assistant_reminder"
        | "delete_assistant_reminder"
        | "list_assistant_approvals"
        | "approve_assistant_action"
        | "reject_assistant_action"
        | "list_assistant_projects"
        | "add_assistant_project"
        | "remove_assistant_project"
        | "list_assistant_sessions"
        | "model_server_status"
        | "start_model_server"
        | "stop_model_server"
        | "choose_llama_server"
        | "choose_models_file"
        | "choose_models_folder"
        | "clear_llama_server"
        | "set_model_server_autostart"
        | "load_server_model"
        | "unload_server_model"
        | "set_assistant_model"
        | "get_phone_status"
        | "set_phone_access"
        | "start_phone_pairing"
        | "cancel_phone_pairing"
        | "list_phones"
        | "remove_phone"
        | "remove_all_phones"
        | "get_tailscale_status"
        | "set_tailscale_serve" => Some(ModuleId::Llm),
        "generate_report" | "cancel_report" | "get_report_sections" | "set_report_sections" => {
            Some(ModuleId::Reports)
        }
        "list_local_tree"
        | "create_local_space"
        | "rename_local_space"
        | "delete_local_space"
        | "create_local_list"
        | "update_local_list"
        | "delete_local_list"
        | "set_local_statuses"
        | "create_local_sprint"
        | "update_local_sprint"
        | "delete_local_sprint"
        | "create_local_label"
        | "delete_local_label"
        | "list_local_tasks"
        | "list_local_calendar"
        | "list_local_unscheduled"
        | "list_local_filter_options"
        | "list_local_statuses"
        | "get_local_task_detail"
        | "create_local_task"
        | "update_local_task"
        | "delete_local_task"
        | "add_local_checklist_item"
        | "update_local_checklist_item"
        | "delete_local_checklist_item"
        | "add_local_comment"
        | "update_local_comment"
        | "delete_local_comment"
        | "add_local_attachment"
        | "delete_local_attachment"
        | "create_local_relation"
        | "delete_local_relation"
        | "ensure_local_tasks_backup"
        | "export_local_tasks_backup"
        | "restore_local_tasks_backup"
        | "import_linear_to_local" => Some(ModuleId::LocalTasks),
        "set_bitbucket_credentials"
        | "clear_bitbucket_credentials"
        | "test_bitbucket_connection"
        | "sync_bitbucket_prs"
        | "list_bitbucket_prs"
        | "set_bitbucket_repo_favorite"
        | "list_bitbucket_repositories"
        | "get_bitbucket_pr_detail"
        | "get_bitbucket_pr_diff" => Some(ModuleId::Bitbucket),
        "get_gitlab_status"
        | "set_gitlab_connection"
        | "clear_gitlab_connection"
        | "sync_gitlab_mrs"
        | "list_gitlab_mrs"
        | "set_gitlab_repo_favorite"
        | "list_gitlab_repositories"
        | "get_gitlab_mr_detail"
        | "get_gitlab_mr_diff" => Some(ModuleId::Gitlab),
        "list_google_calendars"
        | "set_google_calendars"
        | "sync_google_calendar"
        | "list_google_events" => Some(ModuleId::GoogleCalendar),
        "sync_google_tasks"
        | "list_google_tasks"
        | "list_google_tasks_calendar"
        | "list_google_tasks_unscheduled"
        | "list_google_tasks_filter_options"
        | "list_google_tasks_statuses"
        | "get_google_task_detail"
        | "create_google_task"
        | "update_google_task"
        | "delete_google_task" => Some(ModuleId::GoogleTasks),
        "set_jira_credentials"
        | "clear_jira_credentials"
        | "test_jira_connection"
        | "list_jira_projects"
        | "set_jira_projects"
        | "sync_jira"
        | "list_jira_tasks"
        | "list_jira_calendar"
        | "list_jira_unscheduled"
        | "list_jira_filter_options"
        | "list_jira_statuses"
        | "list_jira_users"
        | "get_jira_me"
        | "get_jira_issue_detail" => Some(ModuleId::Jira),
        "list_file_folders" | "add_file_folder" | "remove_file_folder" | "list_files"
        | "read_file_text" | "read_file_pdf" | "file_fingerprint" | "save_file_text"
        | "list_file_edits" | "accept_file_edits" | "undo_file_edits" | "list_file_notes"
        | "add_file_note" | "set_file_note_done" | "delete_file_note" | "build_latex"
        | "read_file_image" | "preview_file" | "tools_status" | "build_tools_image"
        | "mermaid_rendered" | "get_web_tools" | "set_web_tools" => Some(ModuleId::Files),
        "list_google_drive_folders" => Some(ModuleId::GoogleDrive),
        "sync_google_chat"
        | "get_google_chat_catchup"
        | "get_google_chat_messages"
        | "google_chat_open_link" => Some(ModuleId::GoogleChat),
        "sync_gmail"
        | "list_gmail_inbox"
        | "get_gmail_thread"
        | "list_unanswered_mail"
        | "gmail_open_link"
        | "get_mail_sort"
        | "set_mail_sort"
        | "preview_mail_sort"
        | "set_mail_sort_sender"
        | "apply_mail_sort" => Some(ModuleId::Gmail),
        "get_jira_boards" | "set_jira_board" => Some(ModuleId::Jira),
        "list_news"
        | "get_news_story"
        | "set_news_saved"
        | "refresh_news"
        | "news_status"
        | "news_image"
        | "summarise_news_story" => Some(ModuleId::News),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use sqlx::SqlitePool;

    #[test]
    fn every_registered_command_has_an_owner_or_is_core() {
        let src = include_str!("../lib.rs").replace("\r\n", "\n");
        let list = src
            .split("generate_handler![")
            .nth(1)
            .unwrap()
            .split("])")
            .next()
            .unwrap();
        let unguarded: Vec<&str> = list
            .split(',')
            .map(|s| s.trim().rsplit("::").next().unwrap())
            .filter(|s| !s.is_empty())
            .filter(|n| command_owner(n).is_none() && !CORE_COMMANDS.contains(n))
            .collect();
        assert!(unguarded.is_empty(), "unguarded commands: {unguarded:?}");
    }

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[test]
    fn owned_commands_call_require_for_their_owner() {
        for (file, src) in [
            ("mod.rs", include_str!("../commands/mod.rs")),
            ("github.rs", include_str!("../commands/github.rs")),
            ("slack.rs", include_str!("../commands/slack.rs")),
            ("teams.rs", include_str!("../commands/teams.rs")),
            ("docs.rs", include_str!("../commands/docs.rs")),
            ("doc_links.rs", include_str!("../commands/doc_links.rs")),
            ("clickup.rs", include_str!("../commands/clickup.rs")),
            ("reports.rs", include_str!("../commands/reports.rs")),
            ("assistant.rs", include_str!("../commands/assistant.rs")),
            ("phone.rs", include_str!("../commands/phone.rs")),
            ("local_tasks.rs", include_str!("../commands/local_tasks.rs")),
            ("bitbucket.rs", include_str!("../commands/bitbucket.rs")),
            ("gitlab.rs", include_str!("../commands/gitlab.rs")),
            ("google.rs", include_str!("../commands/google.rs")),
            (
                "google_tasks.rs",
                include_str!("../commands/google_tasks.rs"),
            ),
            ("jira.rs", include_str!("../commands/jira.rs")),
            (
                "google_drive.rs",
                include_str!("../commands/google_drive.rs"),
            ),
            ("google_chat.rs", include_str!("../commands/google_chat.rs")),
            ("gmail.rs", include_str!("../commands/gmail.rs")),
            ("mail_sort.rs", include_str!("../commands/mail_sort.rs")),
            ("news.rs", include_str!("../commands/news.rs")),
            ("files.rs", include_str!("../commands/files.rs")),
        ] {
            let src = src.replace("\r\n", "\n");
            for chunk in src.split("#[tauri::command]").skip(1) {
                let name = chunk
                    .split("fn ")
                    .nth(1)
                    .unwrap()
                    .split('(')
                    .next()
                    .unwrap();
                let body = chunk
                    .split(
                        "{
",
                    )
                    .nth(1)
                    .unwrap_or("");
                match command_owner(name) {
                    Some(id) => assert!(
                        body.trim_start().starts_with(&format!(
                            "state.require(crate::modules::ModuleId::{id:?})?;"
                        )),
                        "{file}: {name} must start with require({id:?})"
                    ),
                    None => assert!(CORE_COMMANDS.contains(&name), "{file}: {name}"),
                }
            }
        }
    }

    #[test]
    fn enabling_another_module_does_not_enable_docs() {
        let off = ModuleState {
            enabled: BTreeSet::from([ModuleId::Github]),
            onboarded: true,
        };
        assert!(crate::commands::require_in(&off, ModuleId::Docs).is_err());
        let on = ModuleState {
            enabled: BTreeSet::from([ModuleId::Docs]),
            onboarded: true,
        };
        assert!(crate::commands::require_in(&on, ModuleId::Docs).is_ok());
    }

    #[tokio::test]
    async fn fresh_install_starts_empty_and_not_onboarded() {
        let (_d, pool) = pool().await;
        let s = load_state(&pool).await.unwrap();
        assert!(s.enabled.is_empty());
        assert!(!s.onboarded);
    }

    #[tokio::test]
    async fn existing_install_enables_everything_once() {
        let (_d, pool) = pool().await;
        db::save_setting(&pool, "linear_viewer_id", "u1")
            .await
            .unwrap();
        let s = load_state(&pool).await.unwrap();
        assert_eq!(s.enabled.len(), ModuleId::LEGACY.len());
        assert!(!s.enabled.contains(&ModuleId::Teams));
        assert!(s.onboarded);
        assert_eq!(
            db::load_setting(&pool, "modules_onboarded")
                .await
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[tokio::test]
    async fn legacy_upgrade_does_not_turn_on_bitbucket() {
        let (_d, pool) = pool().await;
        db::save_setting(&pool, "linear_viewer_id", "u1")
            .await
            .unwrap();
        let s = load_state(&pool).await.unwrap();
        assert!(!s.enabled.contains(&ModuleId::Bitbucket));
    }

    #[test]
    fn bitbucket_is_a_code_host_provider() {
        assert_eq!(
            serde_json::to_string(&ModuleId::Bitbucket).unwrap(),
            "\"bitbucket\""
        );
        let on = set(&[ModuleId::Bitbucket, ModuleId::Reports, ModuleId::Linear]);
        assert!(has_capability(Capability::CodeHost, &on));
        assert!(!has_capability(Capability::DocsSource, &on));
        assert!(is_active(ModuleId::Bitbucket, &on));
    }

    #[test]
    fn gitlab_is_a_code_host_provider_and_not_a_legacy_default() {
        assert_eq!(
            serde_json::to_string(&ModuleId::Gitlab).unwrap(),
            "\"gitlab\""
        );
        let on = set(&[ModuleId::Gitlab]);
        assert!(has_capability(Capability::CodeHost, &on));
        assert!(is_active(ModuleId::Gitlab, &on));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::Gitlab));
    }

    #[test]
    fn google_calendar_provides_the_calendar_capability_only() {
        assert_eq!(
            serde_json::to_string(&ModuleId::GoogleCalendar).unwrap(),
            "\"google-calendar\""
        );
        assert_eq!(
            serde_json::to_string(&Capability::Calendar).unwrap(),
            "\"calendar\""
        );
        let on = set(&[ModuleId::GoogleCalendar]);
        assert!(has_capability(Capability::Calendar, &on));
        assert!(!has_capability(Capability::Tracker, &on));
        assert!(is_active(ModuleId::GoogleCalendar, &on));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::GoogleCalendar));
    }

    #[test]
    fn google_tasks_is_a_tracker_provider_and_not_a_legacy_default() {
        assert_eq!(
            serde_json::to_string(&ModuleId::GoogleTasks).unwrap(),
            "\"google-tasks\""
        );
        let on = set(&[ModuleId::GoogleTasks, ModuleId::Reports]);
        assert!(has_capability(Capability::Tracker, &on));
        assert!(is_active(ModuleId::Reports, &on));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::GoogleTasks));
    }

    #[test]
    fn jira_is_a_tracker_provider_and_not_a_legacy_default() {
        assert_eq!(serde_json::to_string(&ModuleId::Jira).unwrap(), "\"jira\"");
        let on = set(&[ModuleId::Jira, ModuleId::Reports]);
        assert!(has_capability(Capability::Tracker, &on));
        assert!(is_active(ModuleId::Reports, &on));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::Jira));
    }

    #[test]
    fn google_drive_provides_a_docs_source() {
        assert_eq!(
            serde_json::to_string(&ModuleId::GoogleDrive).unwrap(),
            "\"google-drive\""
        );
        let on = set(&[ModuleId::GoogleDrive]);
        assert!(has_capability(Capability::DocsSource, &on));
        assert!(!has_capability(Capability::Calendar, &on));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::GoogleDrive));
    }

    #[test]
    fn google_chat_provides_chat_and_gmail_provides_mail() {
        assert_eq!(
            serde_json::to_string(&ModuleId::GoogleChat).unwrap(),
            "\"google-chat\""
        );
        assert_eq!(
            serde_json::to_string(&ModuleId::Gmail).unwrap(),
            "\"gmail\""
        );
        assert_eq!(
            serde_json::to_string(&Capability::Mail).unwrap(),
            "\"mail\""
        );
        assert!(has_capability(
            Capability::Chat,
            &set(&[ModuleId::GoogleChat])
        ));
        let mail = set(&[ModuleId::Gmail]);
        assert!(has_capability(Capability::Mail, &mail));
        assert!(!has_capability(Capability::Chat, &mail));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::Gmail));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::GoogleChat));
    }

    #[test]
    fn google_classroom_is_a_provider_with_no_capabilities() {
        assert_eq!(
            serde_json::to_string(&ModuleId::GoogleClassroom).unwrap(),
            "\"google-classroom\""
        );
        let s = spec(ModuleId::GoogleClassroom);
        assert_eq!(s.kind, ModuleKind::Provider);
        assert!(s.provides.is_empty());
        assert!(s.requires.is_empty());
        assert!(s.optional.is_empty());
        assert!(!ModuleId::LEGACY.contains(&ModuleId::GoogleClassroom));
    }

    #[tokio::test]
    async fn github_login_alone_marks_an_existing_install() {
        let (_d, pool) = pool().await;
        db::save_setting(&pool, "github_login", "octocat")
            .await
            .unwrap();
        let s = load_state(&pool).await.unwrap();
        assert_eq!(s.enabled.len(), ModuleId::LEGACY.len());
        assert!(s.onboarded);
    }

    #[tokio::test]
    async fn unknown_ids_are_dropped_and_bad_json_falls_back() {
        let (_d, pool) = pool().await;
        db::save_setting(
            &pool,
            "modules_enabled",
            r#"["slack","teams","nonexistent"]"#,
        )
        .await
        .unwrap();
        db::save_setting(&pool, "modules_onboarded", "true")
            .await
            .unwrap();
        assert_eq!(
            load_state(&pool).await.unwrap().enabled,
            set(&[ModuleId::Slack, ModuleId::Teams])
        );
        db::save_setting(&pool, "modules_enabled", "{nope")
            .await
            .unwrap();
        let s = load_state(&pool).await.unwrap();
        assert_eq!(s.enabled.len(), ModuleId::LEGACY.len());
        assert!(s.onboarded);
    }

    #[tokio::test]
    async fn stray_onboarded_flag_is_ignored_on_fresh_install() {
        let (_d, pool) = pool().await;
        db::save_setting(&pool, "modules_onboarded", "true")
            .await
            .unwrap();
        let s = load_state(&pool).await.unwrap();
        assert!(s.enabled.is_empty());
        assert!(!s.onboarded);
    }

    #[tokio::test]
    async fn save_then_load_round_trips() {
        let (_d, pool) = pool().await;
        let st = ModuleState {
            enabled: set(&[ModuleId::Linear, ModuleId::Docs]),
            onboarded: true,
        };
        save_state(&pool, &st).await.unwrap();
        assert_eq!(load_state(&pool).await.unwrap(), st);
    }

    fn set(ids: &[ModuleId]) -> BTreeSet<ModuleId> {
        ids.iter().copied().collect()
    }

    #[test]
    fn docs_works_without_a_provider_for_local_folders() {
        // Local folders need no provider, so Docs is active on its own; GitHub
        // (or another docs-source provider) only adds remote sources.
        let on = set(&[ModuleId::Docs]);
        assert!(missing_capabilities(ModuleId::Docs, &on).is_empty());
        assert!(is_active(ModuleId::Docs, &on));
        assert_eq!(spec(ModuleId::Docs).optional, &[Capability::DocsSource]);
    }

    #[test]
    fn clickup_is_a_docs_source_provider() {
        assert!(has_capability(
            Capability::DocsSource,
            &set(&[ModuleId::Clickup])
        ));
        assert_eq!(
            serde_json::to_string(&ModuleId::Clickup).unwrap(),
            "\"clickup\""
        );
    }

    #[test]
    fn reports_optional_capabilities_do_not_block() {
        assert!(is_active(
            ModuleId::Reports,
            &set(&[ModuleId::Reports, ModuleId::Linear])
        ));
        assert!(!is_active(
            ModuleId::Reports,
            &set(&[ModuleId::Reports, ModuleId::Github, ModuleId::Llm])
        ));
    }

    #[test]
    fn local_tasks_provide_the_tracker_without_linear() {
        let on = set(&[ModuleId::Reports, ModuleId::LocalTasks]);
        assert!(has_capability(Capability::Tracker, &on));
        assert!(is_active(ModuleId::Reports, &on));
        assert_eq!(
            serde_json::to_string(&ModuleId::LocalTasks).unwrap(),
            "\"local-tasks\""
        );
    }

    #[test]
    fn teams_is_a_chat_provider() {
        assert_eq!(spec(ModuleId::Teams).kind, ModuleKind::Provider);
        assert!(has_capability(Capability::Chat, &set(&[ModuleId::Teams])));
        assert!(is_active(ModuleId::Teams, &set(&[ModuleId::Teams])));
        assert_eq!(
            serde_json::to_string(&ModuleId::Teams).unwrap(),
            "\"teams\""
        );
    }

    #[test]
    fn providers_are_active_iff_enabled() {
        assert!(is_active(ModuleId::Slack, &set(&[ModuleId::Slack])));
        assert!(!is_active(ModuleId::Slack, &set(&[])));
    }

    #[test]
    fn ids_serialize_kebab_case() {
        assert_eq!(
            serde_json::to_string(&ModuleId::LinkPreviews).unwrap(),
            "\"link-previews\""
        );
        assert_eq!(
            serde_json::to_string(&Capability::CodeHost).unwrap(),
            "\"code-host\""
        );
    }

    #[test]
    fn every_id_has_a_spec() {
        for id in all_ids() {
            assert_eq!(spec(id).id, id);
        }
    }

    #[test]
    fn news_is_a_standalone_feature_and_not_a_legacy_default() {
        assert_eq!(serde_json::to_string(&ModuleId::News).unwrap(), "\"news\"");
        let s = spec(ModuleId::News);
        assert_eq!(s.kind, ModuleKind::Feature);
        assert!(s.provides.is_empty());
        assert!(s.requires.is_empty());
        assert!(s.optional.is_empty());
        assert!(is_active(ModuleId::News, &set(&[ModuleId::News])));
        assert!(!ModuleId::LEGACY.contains(&ModuleId::News));
    }
}
