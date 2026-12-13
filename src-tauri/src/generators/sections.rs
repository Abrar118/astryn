//! The sections a report can contain, as a list of providers. Each entry names
//! its module gate (it is offered only while one of those modules is active),
//! the report kinds that have it, and how it renders into the fact sheet.
//! The user's choice per report kind is stored in the settings table.
//!
//! Adding a source (calendar events, chat or mail highlights, a new tracker's
//! tasks) is one `SectionDef` below plus a loader in `facts::assemble` that
//! fills its rows; the picker, persistence, fact sheet and prompt follow.

use std::collections::BTreeSet;

use serde::Serialize;
use sqlx::SqlitePool;

use super::facts::{self, ReportFacts, ReportKind, WindowArgs};
use crate::db;
use crate::db::code_host::{PrTables, BITBUCKET, GITHUB, GITLAB};
use crate::modules::{self, ModuleId};

#[derive(Debug)]
pub struct SectionDef {
    /// Stable id, persisted in the settings table.
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub kinds: &'static [ReportKind],
    /// Offered while any of these modules is active.
    pub modules: &'static [ModuleId],
    /// The section's heading in the fact sheet (and the LLM's output).
    pub heading: fn(&WindowArgs) -> String,
    /// The section's bullet lines; empty renders "Nothing to report".
    pub lines: fn(&ReportFacts) -> Vec<String>,
}

use ReportKind::{Daily, Weekly};

const TRACKERS: &[ModuleId] = &[
    ModuleId::Linear,
    ModuleId::LocalTasks,
    ModuleId::GoogleTasks,
    ModuleId::Jira,
];
const CODE_HOSTS: &[ModuleId] = &[ModuleId::Github, ModuleId::Bitbucket, ModuleId::Gitlab];
/// Each code host's PR cache tables (same columns in all three).
const PR_TABLES: [(ModuleId, PrTables); 3] = [
    (ModuleId::Github, GITHUB),
    (ModuleId::Bitbucket, BITBUCKET),
    (ModuleId::Gitlab, GITLAB),
];

/// In fact-sheet order.
pub static SECTIONS: [SectionDef; 7] = [
    SectionDef {
        id: "tasks.completed",
        label: "Completed",
        group: "Tasks",
        kinds: &[Daily, Weekly],
        modules: TRACKERS,
        heading: |w| match w.kind {
            Daily => format!("Done since {}", w.since_label),
            Weekly => "Completed this week".to_string(),
        },
        lines: |f| f.completed.iter().map(facts::issue_line).collect(),
    },
    SectionDef {
        id: "prs.merged",
        label: "Merged pull requests",
        group: "Pull requests",
        kinds: &[Daily, Weekly],
        modules: CODE_HOSTS,
        heading: |_| "Merged pull requests".to_string(),
        lines: |f| {
            f.merged_prs
                .iter()
                .map(|p| facts::pr_line(p, true))
                .collect()
        },
    },
    SectionDef {
        id: "tasks.in_progress",
        label: "In progress",
        group: "Tasks",
        kinds: &[Daily, Weekly],
        modules: TRACKERS,
        heading: |_| "In progress".to_string(),
        lines: |f| f.in_progress.iter().map(facts::issue_line).collect(),
    },
    SectionDef {
        id: "tasks.due_today",
        label: "Due today",
        group: "Tasks",
        kinds: &[Daily],
        modules: TRACKERS,
        heading: |_| "Due today".to_string(),
        lines: |f| f.due_today.iter().map(facts::issue_line).collect(),
    },
    SectionDef {
        id: "tasks.new",
        label: "New this week",
        group: "Tasks",
        kinds: &[Weekly],
        modules: TRACKERS,
        heading: |_| "New this week".to_string(),
        lines: |f| f.new_this_week.iter().map(facts::issue_line).collect(),
    },
    SectionDef {
        id: "tasks.blocked",
        label: "Blocked",
        group: "Tasks",
        kinds: &[Daily, Weekly],
        modules: TRACKERS,
        heading: |_| "Blocked".to_string(),
        lines: |f| {
            f.blocked
                .iter()
                .map(|b| {
                    format!(
                        "{} — blocked by {}",
                        facts::issue_line(&b.issue),
                        b.blockers.join(", ")
                    )
                })
                .collect()
        },
    },
    SectionDef {
        id: "prs.open",
        label: "Open pull requests",
        group: "Pull requests",
        kinds: &[Daily, Weekly],
        modules: CODE_HOSTS,
        heading: |_| "Open pull requests".to_string(),
        lines: |f| {
            f.open_prs
                .iter()
                .map(|p| facts::pr_line(p, false))
                .collect()
        },
    },
];

fn setting_key(kind: ReportKind) -> &'static str {
    match kind {
        Daily => "report_sections_daily",
        Weekly => "report_sections_weekly",
    }
}

/// The sections offered for `kind` right now: this kind's, with an active module.
pub fn available(kind: ReportKind, enabled: &BTreeSet<ModuleId>) -> Vec<&'static SectionDef> {
    SECTIONS
        .iter()
        .filter(|s| s.kinds.contains(&kind))
        .filter(|s| s.modules.iter().any(|&m| modules::is_active(m, enabled)))
        .collect()
}

/// The PR cache tables of the active code hosts.
pub fn pr_tables(enabled: &BTreeSet<ModuleId>) -> Vec<&'static str> {
    PR_TABLES
        .iter()
        .filter(|(m, _)| modules::is_active(*m, enabled))
        .map(|(_, t)| t.prs)
        .collect()
}

fn parse_stored(stored: Option<&str>) -> Option<Vec<String>> {
    serde_json::from_str(stored?).ok()
}

/// What goes into the report: the stored choice, or every available section
/// when none was stored. Only available sections, in fact-sheet order.
pub fn selected(
    kind: ReportKind,
    stored: Option<&str>,
    enabled: &BTreeSet<ModuleId>,
) -> Vec<&'static SectionDef> {
    let ids = parse_stored(stored);
    available(kind, enabled)
        .into_iter()
        .filter(|s| ids.as_ref().is_none_or(|ids| ids.iter().any(|i| i == s.id)))
        .collect()
}

pub async fn load_selected(
    pool: &SqlitePool,
    kind: ReportKind,
    enabled: &BTreeSet<ModuleId>,
) -> Result<Vec<&'static SectionDef>, sqlx::Error> {
    let stored = db::load_setting(pool, setting_key(kind)).await?;
    Ok(selected(kind, stored.as_deref(), enabled))
}

/// One checklist row for the Reports page.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SectionInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub selected: bool,
}

pub async fn list_info(
    pool: &SqlitePool,
    kind: ReportKind,
    enabled: &BTreeSet<ModuleId>,
) -> Result<Vec<SectionInfo>, sqlx::Error> {
    let on: Vec<&str> = load_selected(pool, kind, enabled)
        .await?
        .iter()
        .map(|s| s.id)
        .collect();
    Ok(available(kind, enabled)
        .into_iter()
        .map(|s| SectionInfo {
            id: s.id,
            label: s.label,
            group: s.group,
            selected: on.contains(&s.id),
        })
        .collect())
}

/// Store the user's choice for `kind`. `ids` covers the sections on offer;
/// choices for sections whose module is currently off are kept for later.
pub async fn save_selection(
    pool: &SqlitePool,
    kind: ReportKind,
    ids: &[String],
    enabled: &BTreeSet<ModuleId>,
) -> Result<(), sqlx::Error> {
    let stored = db::load_setting(pool, setting_key(kind)).await?;
    let offered: Vec<&str> = available(kind, enabled).iter().map(|s| s.id).collect();
    let keep: Vec<&str> = SECTIONS
        .iter()
        .filter(|s| s.kinds.contains(&kind))
        .filter(|s| {
            if offered.contains(&s.id) {
                ids.iter().any(|i| i == s.id)
            } else {
                // Not offered now (module off): leave the earlier choice as it was.
                parse_stored(stored.as_deref()).is_none_or(|old| old.iter().any(|i| i == s.id))
            }
        })
        .map(|s| s.id)
        .collect();
    let json = serde_json::to_string(&keep).expect("string list serializes");
    db::save_setting(pool, setting_key(kind), &json).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(ids: &[ModuleId]) -> BTreeSet<ModuleId> {
        ids.iter().copied().collect()
    }

    fn ids(defs: &[&SectionDef]) -> Vec<&'static str> {
        defs.iter().map(|s| s.id).collect()
    }

    #[test]
    fn sections_follow_active_modules_and_report_kind() {
        let linear = on(&[ModuleId::Reports, ModuleId::Linear]);
        let daily = ids(&available(Daily, &linear));
        assert!(daily.contains(&"tasks.due_today") && !daily.contains(&"tasks.new"));
        assert!(!daily.contains(&"prs.open"), "no code host is active");
        let with_gitlab = on(&[ModuleId::Reports, ModuleId::Linear, ModuleId::Gitlab]);
        assert!(ids(&available(Weekly, &with_gitlab)).contains(&"prs.open"));
        assert_eq!(pr_tables(&with_gitlab), vec!["gitlab_mrs"]);
        let all_hosts = on(&[
            ModuleId::Reports,
            ModuleId::Linear,
            ModuleId::Github,
            ModuleId::Bitbucket,
            ModuleId::Gitlab,
        ]);
        assert_eq!(
            pr_tables(&all_hosts),
            vec!["github_prs", "bitbucket_prs", "gitlab_mrs"]
        );
    }

    #[test]
    fn nothing_stored_means_everything_on_offer_and_unknown_ids_are_ignored() {
        let linear = on(&[ModuleId::Reports, ModuleId::Linear]);
        let all = ids(&available(Daily, &linear));
        assert_eq!(ids(&selected(Daily, None, &linear)), all);
        assert_eq!(ids(&selected(Daily, Some("not json"), &linear)), all);
        let some = selected(Daily, Some(r#"["tasks.blocked","gone.section"]"#), &linear);
        assert_eq!(ids(&some), vec!["tasks.blocked"]);
    }

    #[tokio::test]
    async fn the_choice_is_saved_per_kind_and_survives_a_module_being_off() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let with_pr = on(&[ModuleId::Reports, ModuleId::Linear, ModuleId::Github]);
        let no_pr = on(&[ModuleId::Reports, ModuleId::Linear]);

        let pick = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        save_selection(
            &pool,
            Daily,
            &pick(&["tasks.blocked", "prs.open"]),
            &with_pr,
        )
        .await
        .unwrap();
        let rows = list_info(&pool, Daily, &with_pr).await.unwrap();
        let chosen: Vec<_> = rows.iter().filter(|r| r.selected).map(|r| r.id).collect();
        assert_eq!(chosen, vec!["tasks.blocked", "prs.open"]);
        // Weekly is untouched.
        assert!(list_info(&pool, Weekly, &with_pr)
            .await
            .unwrap()
            .iter()
            .all(|r| r.selected));

        // Saving while GitHub is off keeps the PR choice for when it returns.
        save_selection(&pool, Daily, &pick(&["tasks.in_progress"]), &no_pr)
            .await
            .unwrap();
        let back = list_info(&pool, Daily, &with_pr).await.unwrap();
        let chosen: Vec<_> = back.iter().filter(|r| r.selected).map(|r| r.id).collect();
        assert_eq!(chosen, vec!["tasks.in_progress", "prs.open"]);
    }
}
