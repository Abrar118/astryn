//! Which OAuth scopes each Google module needs, and the reconnect rule.
//!
//! This table is the one place a new Google module declares its scopes: add
//! one `(ModuleId, &[scope, ...])` line to `MODULE_SCOPES` (plus its
//! `ModuleId`/manifest entry). The union over the enabled modules is what
//! sign-in requests; a module whose scopes the stored grant lacks shows
//! "Reconnect to grant ...".

use std::collections::BTreeSet;

use crate::modules::ModuleId;

pub const CALENDAR_READONLY: &str = "https://www.googleapis.com/auth/calendar.readonly";
pub const TASKS: &str = "https://www.googleapis.com/auth/tasks";
pub const DRIVE_READONLY: &str = "https://www.googleapis.com/auth/drive.readonly";

const CHAT_SPACES_READONLY: &str = "https://www.googleapis.com/auth/chat.spaces.readonly";
const CHAT_MESSAGES_READONLY: &str = "https://www.googleapis.com/auth/chat.messages.readonly";
const CHAT_READSTATE_READONLY: &str =
    "https://www.googleapis.com/auth/chat.users.readstate.readonly";
const CHAT_MEMBERSHIPS_READONLY: &str = "https://www.googleapis.com/auth/chat.memberships.readonly";
pub const GMAIL_READONLY: &str = "https://www.googleapis.com/auth/gmail.readonly";

/// Requested with every sign-in so the account email can be shown.
pub const IDENTITY_SCOPES: [&str; 2] = ["openid", "email"];

/// module -> scopes. Only modules that exist belong here.
const MODULE_SCOPES: &[(ModuleId, &[&str])] = &[
    (ModuleId::GoogleCalendar, &[CALENDAR_READONLY]),
    (ModuleId::GoogleTasks, &[TASKS]),
    (ModuleId::GoogleDrive, &[DRIVE_READONLY]),
    (
        ModuleId::GoogleChat,
        &[
            CHAT_SPACES_READONLY,
            CHAT_MESSAGES_READONLY,
            CHAT_READSTATE_READONLY,
            CHAT_MEMBERSHIPS_READONLY,
        ],
    ),
    (ModuleId::Gmail, &[GMAIL_READONLY]),
];

pub fn module_scopes(id: ModuleId) -> &'static [&'static str] {
    MODULE_SCOPES
        .iter()
        .find(|(m, _)| *m == id)
        .map(|(_, s)| *s)
        .unwrap_or(&[])
}

/// Enabled Google modules, in table order.
pub fn enabled_google_modules(enabled: &BTreeSet<ModuleId>) -> Vec<ModuleId> {
    MODULE_SCOPES
        .iter()
        .map(|(m, _)| *m)
        .filter(|m| enabled.contains(m))
        .collect()
}

/// The identity scopes plus every enabled Google module's scopes, deduplicated.
pub fn required_scopes(enabled: &BTreeSet<ModuleId>) -> Vec<String> {
    let mut out: Vec<String> = IDENTITY_SCOPES.iter().map(|s| s.to_string()).collect();
    for m in enabled_google_modules(enabled) {
        for s in module_scopes(m) {
            if !out.iter().any(|o| o == s) {
                out.push(s.to_string());
            }
        }
    }
    out
}

/// Enabled Google modules whose scopes the stored grant does not fully cover.
pub fn needs_reconnect(granted: &[String], enabled: &BTreeSet<ModuleId>) -> Vec<ModuleId> {
    enabled_google_modules(enabled)
        .into_iter()
        .filter(|m| {
            module_scopes(*m)
                .iter()
                .any(|s| !granted.iter().any(|g| g == s))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[ModuleId]) -> BTreeSet<ModuleId> {
        ids.iter().copied().collect()
    }

    #[test]
    fn scope_union_is_identity_plus_enabled_google_modules() {
        assert_eq!(required_scopes(&set(&[])), vec!["openid", "email"]);
        let on = set(&[ModuleId::GoogleCalendar, ModuleId::Linear]);
        assert_eq!(
            required_scopes(&on),
            vec!["openid", "email", CALENDAR_READONLY]
        );
    }

    #[test]
    fn missing_scope_asks_for_reconnect() {
        let on = set(&[ModuleId::GoogleCalendar]);
        let identity_only = vec!["openid".to_string()];
        assert_eq!(
            needs_reconnect(&identity_only, &on),
            vec![ModuleId::GoogleCalendar]
        );
        let full = vec!["openid".to_string(), CALENDAR_READONLY.to_string()];
        assert!(needs_reconnect(&full, &on).is_empty());
        // A module that is off never asks.
        assert!(needs_reconnect(&identity_only, &set(&[ModuleId::Slack])).is_empty());
    }

    #[test]
    fn google_tasks_needs_the_read_write_tasks_scope() {
        assert_eq!(module_scopes(ModuleId::GoogleTasks), [TASKS]);
        let on = set(&[ModuleId::GoogleTasks]);
        assert_eq!(
            needs_reconnect(&["openid".to_string()], &on),
            vec![ModuleId::GoogleTasks]
        );
        // A grant of calendar alone does not cover tasks.
        let cal = vec![CALENDAR_READONLY.to_string()];
        assert_eq!(needs_reconnect(&cal, &on), vec![ModuleId::GoogleTasks]);
    }

    #[test]
    fn chat_and_mail_ask_only_read_only_scopes() {
        for m in [ModuleId::GoogleChat, ModuleId::Gmail] {
            assert!(module_scopes(m).iter().all(|s| s.ends_with(".readonly")));
        }
        assert_eq!(module_scopes(ModuleId::GoogleChat).len(), 4);
    }

    #[test]
    fn only_table_modules_have_scopes() {
        assert_eq!(module_scopes(ModuleId::GoogleCalendar), [CALENDAR_READONLY]);
        assert_eq!(module_scopes(ModuleId::GoogleDrive), [DRIVE_READONLY]);
        assert!(module_scopes(ModuleId::Teams).is_empty());
    }
}
