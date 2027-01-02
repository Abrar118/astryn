//! Which OAuth scopes each Google module needs, which modules accept a single
//! account vs many, and the per-account reconnect rule.
//!
//! This table is the one place a Google module declares its scopes: add one
//! `(ModuleId, &[scope, ...])` line to `MODULE_SCOPES` (plus its `ModuleId`/
//! manifest entry).

use std::collections::BTreeSet;

use crate::modules::ModuleId;

pub const CALENDAR_READONLY: &str = "https://www.googleapis.com/auth/calendar.readonly";
pub const CALENDAR_EVENTS: &str = "https://www.googleapis.com/auth/calendar.events";
pub const TASKS: &str = "https://www.googleapis.com/auth/tasks";
pub const DRIVE_READONLY: &str = "https://www.googleapis.com/auth/drive.readonly";

const CHAT_SPACES_READONLY: &str = "https://www.googleapis.com/auth/chat.spaces.readonly";
const CHAT_MESSAGES_READONLY: &str = "https://www.googleapis.com/auth/chat.messages.readonly";
const CHAT_READSTATE_READONLY: &str =
    "https://www.googleapis.com/auth/chat.users.readstate.readonly";
const CHAT_MEMBERSHIPS_READONLY: &str = "https://www.googleapis.com/auth/chat.memberships.readonly";
pub const GMAIL_READONLY: &str = "https://www.googleapis.com/auth/gmail.readonly";
/// Read, send, label and archive, but not delete for good. Asked instead of
/// read-only while the assistant may change Gmail.
pub const GMAIL_MODIFY: &str = "https://www.googleapis.com/auth/gmail.modify";
/// Asked only while the owner lets the assistant send chat messages.
pub const CHAT_CREATE: &str = "https://www.googleapis.com/auth/chat.messages.create";
pub const CLASSROOM_COURSES_READONLY: &str =
    "https://www.googleapis.com/auth/classroom.courses.readonly";
pub const CLASSROOM_COURSEWORK_ME_READONLY: &str =
    "https://www.googleapis.com/auth/classroom.coursework.me.readonly";
const CLASSROOM_SUBMISSIONS_ME_READONLY: &str =
    "https://www.googleapis.com/auth/classroom.student-submissions.me.readonly";
pub const CLASSROOM_ANNOUNCEMENTS_READONLY: &str =
    "https://www.googleapis.com/auth/classroom.announcements.readonly";
pub const CLASSROOM_MATERIALS_READONLY: &str =
    "https://www.googleapis.com/auth/classroom.courseworkmaterials.readonly";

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
    (
        ModuleId::GoogleClassroom,
        &[
            CLASSROOM_COURSES_READONLY,
            CLASSROOM_COURSEWORK_ME_READONLY,
            CLASSROOM_ANNOUNCEMENTS_READONLY,
            CLASSROOM_MATERIALS_READONLY,
        ],
    ),
];

/// Every Google module id, in table order.
pub fn all_google_modules() -> Vec<ModuleId> {
    MODULE_SCOPES.iter().map(|(m, _)| *m).collect()
}

pub fn is_google_module(id: ModuleId) -> bool {
    MODULE_SCOPES.iter().any(|(m, _)| *m == id)
}

/// Chat and Tasks accept exactly one Google account; Gmail, Calendar and Drive
/// accept any number.
pub fn is_single_account(id: ModuleId) -> bool {
    matches!(id, ModuleId::GoogleChat | ModuleId::GoogleTasks)
}

/// Canonical DB string for a Google module (`"gmail"`, `"google-calendar"`, ...).
pub fn module_key(id: ModuleId) -> Option<&'static str> {
    match id {
        ModuleId::Gmail => Some("gmail"),
        ModuleId::GoogleCalendar => Some("google-calendar"),
        ModuleId::GoogleDrive => Some("google-drive"),
        ModuleId::GoogleChat => Some("google-chat"),
        ModuleId::GoogleTasks => Some("google-tasks"),
        ModuleId::GoogleClassroom => Some("google-classroom"),
        _ => None,
    }
}

pub fn parse_module_key(s: &str) -> Option<ModuleId> {
    match s {
        "gmail" => Some(ModuleId::Gmail),
        "google-calendar" => Some(ModuleId::GoogleCalendar),
        "google-drive" => Some(ModuleId::GoogleDrive),
        "google-chat" => Some(ModuleId::GoogleChat),
        "google-tasks" => Some(ModuleId::GoogleTasks),
        "google-classroom" => Some(ModuleId::GoogleClassroom),
        _ => None,
    }
}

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

/// The extra scopes of `extra` that belong to module `m`.
fn extra_for(m: ModuleId, extra: &[&'static str]) -> Vec<&'static str> {
    let owned = match m {
        ModuleId::GoogleCalendar => CALENDAR_EVENTS,
        ModuleId::Gmail => GMAIL_MODIFY,
        ModuleId::GoogleChat => CHAT_CREATE,
        _ => return Vec::new(),
    };
    extra.iter().copied().filter(|s| *s == owned).collect()
}

/// The identity scopes plus the scopes of `services` only, and whatever of
/// `extra` belongs to them, deduplicated in canonical table order.
pub fn scopes_for_modules(services: &BTreeSet<ModuleId>, extra: &[&'static str]) -> Vec<String> {
    let mut out: Vec<String> = IDENTITY_SCOPES.iter().map(|s| s.to_string()).collect();
    for m in enabled_google_modules(services) {
        let extra = extra_for(m, extra);
        for s in module_scopes(m) {
            // Modify covers reading, so it is asked in place of read-only.
            if *s == GMAIL_READONLY && extra.contains(&GMAIL_MODIFY) {
                continue;
            }
            if !out.iter().any(|o| o == s) {
                out.push(s.to_string());
            }
        }
        for s in extra {
            if !out.iter().any(|o| o == s) {
                out.push(s.to_string());
            }
        }
    }
    out
}

/// Whether a granted scope satisfies a wanted one. Classroom has two names for
/// read-only access to one's own coursework and grades; Google may report either.
fn covers(granted: &str, wanted: &str) -> bool {
    granted == wanted
        || (wanted == CLASSROOM_COURSEWORK_ME_READONLY
            && granted == CLASSROOM_SUBMISSIONS_ME_READONLY)
        || (wanted == GMAIL_READONLY && granted == GMAIL_MODIFY)
}

/// Assigned AND enabled Google modules whose scopes `granted` does not fully cover.
/// `extra` lists additional scopes required on Calendar and Gmail accounts.
pub fn needs_reconnect_for(
    granted: &[String],
    assigned: &[ModuleId],
    enabled: &BTreeSet<ModuleId>,
    extra: &[&'static str],
) -> Vec<ModuleId> {
    enabled_google_modules(enabled)
        .into_iter()
        .filter(|m| assigned.contains(m))
        .filter(|m| {
            module_scopes(*m)
                .iter()
                .copied()
                .chain(extra_for(*m, extra))
                .any(|s| !granted.iter().any(|g| covers(g, s)))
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
    fn gmail_modify_is_asked_in_place_of_read_only_and_covers_it() {
        let chosen = set(&[ModuleId::Gmail]);
        let asked = scopes_for_modules(&chosen, &[GMAIL_MODIFY, CALENDAR_EVENTS]);
        assert_eq!(asked, vec!["openid", "email", GMAIL_MODIFY]);
        let old = [GMAIL_READONLY.to_string()];
        let new = [GMAIL_MODIFY.to_string()];
        let assigned = [ModuleId::Gmail];
        assert_eq!(
            needs_reconnect_for(&old, &assigned, &chosen, &[GMAIL_MODIFY]),
            vec![ModuleId::Gmail]
        );
        assert!(needs_reconnect_for(&new, &assigned, &chosen, &[GMAIL_MODIFY]).is_empty());
        assert!(needs_reconnect_for(&new, &assigned, &chosen, &[]).is_empty());
    }

    #[test]
    fn scope_union_matches_only_chosen_services_plus_identity() {
        assert_eq!(scopes_for_modules(&set(&[]), &[]), vec!["openid", "email"]);
        let chosen = set(&[ModuleId::Gmail, ModuleId::GoogleDrive, ModuleId::Linear]);
        assert_eq!(
            scopes_for_modules(&chosen, &[]),
            vec!["openid", "email", DRIVE_READONLY, GMAIL_READONLY]
        );
        // Calendar, Chat, Tasks scopes are NOT requested when not chosen.
        let scopes = scopes_for_modules(&set(&[ModuleId::Gmail]), &[]);
        assert_eq!(scopes, vec!["openid", "email", GMAIL_READONLY]);
    }

    #[test]
    fn calendar_extra_applies_only_to_calendar_when_passed() {
        let extra = [CALENDAR_EVENTS];
        // Gmail alone never gets calendar.events even when extra is passed.
        assert_eq!(
            scopes_for_modules(&set(&[ModuleId::Gmail]), &extra),
            vec!["openid", "email", GMAIL_READONLY]
        );
        // Calendar without extra only asks for readonly.
        assert_eq!(
            scopes_for_modules(&set(&[ModuleId::GoogleCalendar]), &[]),
            vec!["openid", "email", CALENDAR_READONLY]
        );
        // Calendar with extra asks for both readonly and events.
        assert_eq!(
            scopes_for_modules(&set(&[ModuleId::GoogleCalendar]), &extra),
            vec!["openid", "email", CALENDAR_READONLY, CALENDAR_EVENTS]
        );

        let on = set(&[ModuleId::GoogleCalendar, ModuleId::Gmail]);
        let ro_only = vec![
            "openid".to_string(),
            CALENDAR_READONLY.to_string(),
            GMAIL_READONLY.to_string(),
        ];
        assert!(needs_reconnect_for(&ro_only, &[ModuleId::GoogleCalendar], &on, &[]).is_empty());
        assert_eq!(
            needs_reconnect_for(&ro_only, &[ModuleId::GoogleCalendar], &on, &extra),
            vec![ModuleId::GoogleCalendar]
        );
        assert!(needs_reconnect_for(&ro_only, &[ModuleId::Gmail], &on, &extra).is_empty());
        let with_write = vec![
            "openid".to_string(),
            CALENDAR_READONLY.to_string(),
            CALENDAR_EVENTS.to_string(),
            GMAIL_READONLY.to_string(),
        ];
        assert!(
            needs_reconnect_for(&with_write, &[ModuleId::GoogleCalendar], &on, &extra).is_empty()
        );
    }

    #[test]
    fn reconnect_checks_only_assigned_and_enabled_services() {
        let on = set(&[ModuleId::GoogleCalendar, ModuleId::Gmail]);
        let identity_only = vec!["openid".to_string()];
        // Assigned only to Calendar -> Gmail never asks for reconnect on this account.
        assert_eq!(
            needs_reconnect_for(&identity_only, &[ModuleId::GoogleCalendar], &on, &[]),
            vec![ModuleId::GoogleCalendar]
        );
        let cal = vec!["openid".to_string(), CALENDAR_READONLY.to_string()];
        assert!(needs_reconnect_for(&cal, &[ModuleId::GoogleCalendar], &on, &[]).is_empty());
        // Assigned to Calendar & Gmail, but Gmail is disabled -> no reconnect.
        let cal_only_on = set(&[ModuleId::GoogleCalendar]);
        assert!(needs_reconnect_for(
            &cal,
            &[ModuleId::GoogleCalendar, ModuleId::Gmail],
            &cal_only_on,
            &[]
        )
        .is_empty());
    }

    #[test]
    fn classroom_accepts_either_name_of_the_own_work_scope() {
        let m = ModuleId::GoogleClassroom;
        let mut granted: Vec<String> = module_scopes(m).iter().map(|s| s.to_string()).collect();
        let i = granted
            .iter()
            .position(|s| s == CLASSROOM_COURSEWORK_ME_READONLY)
            .unwrap();
        granted[i] = CLASSROOM_SUBMISSIONS_ME_READONLY.into();
        assert!(needs_reconnect_for(&granted, &[m], &set(&[m]), &[]).is_empty());
        granted.remove(i);
        assert_eq!(
            needs_reconnect_for(&granted, &[m], &set(&[m]), &[]),
            vec![m]
        );
    }

    #[test]
    fn google_tasks_needs_the_read_write_tasks_scope() {
        assert_eq!(module_scopes(ModuleId::GoogleTasks), [TASKS]);
        let on = set(&[ModuleId::GoogleTasks]);
        assert_eq!(
            needs_reconnect_for(&["openid".to_string()], &[ModuleId::GoogleTasks], &on, &[]),
            vec![ModuleId::GoogleTasks]
        );
        let cal = vec![CALENDAR_READONLY.to_string()];
        assert_eq!(
            needs_reconnect_for(&cal, &[ModuleId::GoogleTasks], &on, &[]),
            vec![ModuleId::GoogleTasks]
        );
    }

    #[test]
    fn chat_and_mail_ask_only_read_only_scopes() {
        for m in [
            ModuleId::GoogleChat,
            ModuleId::Gmail,
            ModuleId::GoogleClassroom,
        ] {
            assert!(module_scopes(m).iter().all(|s| s.ends_with(".readonly")));
        }
        assert_eq!(module_scopes(ModuleId::GoogleChat).len(), 4);
        assert_eq!(module_scopes(ModuleId::GoogleClassroom).len(), 4);
    }

    #[test]
    fn single_account_and_module_keys_match_manifest() {
        assert!(is_single_account(ModuleId::GoogleChat));
        assert!(is_single_account(ModuleId::GoogleTasks));
        assert!(!is_single_account(ModuleId::Gmail));
        assert!(!is_single_account(ModuleId::GoogleCalendar));
        assert!(!is_single_account(ModuleId::GoogleDrive));
        assert!(!is_single_account(ModuleId::GoogleClassroom));
        for m in all_google_modules() {
            let k = module_key(m).unwrap();
            assert_eq!(parse_module_key(k), Some(m));
        }
        assert_eq!(module_key(ModuleId::Teams), None);
        assert_eq!(parse_module_key("teams"), None);
    }
}
