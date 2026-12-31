//! Screens the owner can switch off on top of their module (backlog item 2).
//! Stored as the set of *disabled* screens so new screens default to on.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::{all_ids, spec, Capability, ModuleId, ModuleKind};
use crate::db;

/// Ids match the frontend view ids, which are already persisted in tab layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ScreenId {
    #[serde(rename = "list")]
    Issues,
    #[serde(rename = "inbox")]
    Inbox,
}

/// One screen switch scoped to the integration that provides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenSwitch {
    pub module: ModuleId,
    pub screen: ScreenId,
}

/// Provider modules that can own `screen`, derived from the module manifest.
pub fn owners(screen: ScreenId) -> Vec<ModuleId> {
    let caps: &[Capability] = match screen {
        ScreenId::Issues => &[Capability::Tracker],
        ScreenId::Inbox => &[
            Capability::Notifications,
            Capability::Chat,
            Capability::Mail,
        ],
    };
    all_ids()
        .filter(|&id| {
            let s = spec(id);
            s.kind == ModuleKind::Provider && s.provides.iter().any(|c| caps.contains(c))
        })
        .collect()
}

const DISABLED_KEY: &str = "screens_disabled";

/// Missing key or malformed JSON means every screen is on; unknown entries are dropped.
/// Old string entries (e.g. `"inbox"`) expand to every owner module for that screen.
pub async fn load_disabled(pool: &SqlitePool) -> Result<BTreeSet<ScreenSwitch>, sqlx::Error> {
    let Some(raw) = db::load_setting(pool, DISABLED_KEY).await? else {
        return Ok(BTreeSet::new());
    };
    let items = serde_json::from_str::<Vec<serde_json::Value>>(&raw).unwrap_or_default();
    let mut out = BTreeSet::new();
    for v in items {
        match v {
            serde_json::Value::String(_) => {
                if let Ok(screen) = serde_json::from_value::<ScreenId>(v) {
                    for module in owners(screen) {
                        out.insert(ScreenSwitch { module, screen });
                    }
                }
            }
            other => {
                if let Ok(sw) = serde_json::from_value::<ScreenSwitch>(other) {
                    out.insert(sw);
                }
            }
        }
    }
    Ok(out)
}

pub async fn save_disabled(
    pool: &SqlitePool,
    disabled: &BTreeSet<ScreenSwitch>,
) -> Result<(), sqlx::Error> {
    let json = serde_json::to_string(disabled).expect("screen switches serialize");
    db::save_setting(pool, DISABLED_KEY, &json).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn missing_key_means_everything_on() {
        let (_d, pool) = pool().await;
        assert!(load_disabled(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn round_trips_and_uses_camel_case_view_ids() {
        let (_d, pool) = pool().await;
        let set = BTreeSet::from([
            ScreenSwitch {
                module: ModuleId::Slack,
                screen: ScreenId::Inbox,
            },
            ScreenSwitch {
                module: ModuleId::Linear,
                screen: ScreenId::Issues,
            },
        ]);
        save_disabled(&pool, &set).await.unwrap();
        assert_eq!(load_disabled(&pool).await.unwrap(), set);
        let raw = db::load_setting(&pool, DISABLED_KEY)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            raw,
            r#"[{"module":"linear","screen":"list"},{"module":"slack","screen":"inbox"}]"#
        );
    }

    #[tokio::test]
    async fn old_string_entries_expand_to_all_owners() {
        let (_d, pool) = pool().await;
        db::save_setting(&pool, DISABLED_KEY, r#"["inbox","list"]"#)
            .await
            .unwrap();
        let expected: BTreeSet<ScreenSwitch> = [
            (ModuleId::Linear, ScreenId::Inbox),
            (ModuleId::Slack, ScreenId::Inbox),
            (ModuleId::Teams, ScreenId::Inbox),
            (ModuleId::GoogleChat, ScreenId::Inbox),
            (ModuleId::Gmail, ScreenId::Inbox),
            (ModuleId::Linear, ScreenId::Issues),
            (ModuleId::LocalTasks, ScreenId::Issues),
            (ModuleId::GoogleTasks, ScreenId::Issues),
            (ModuleId::Jira, ScreenId::Issues),
        ]
        .into_iter()
        .map(|(module, screen)| ScreenSwitch { module, screen })
        .collect();
        assert_eq!(load_disabled(&pool).await.unwrap(), expected);
    }

    #[tokio::test]
    async fn mixed_old_and_new_entries_merge() {
        let (_d, pool) = pool().await;
        db::save_setting(
            &pool,
            DISABLED_KEY,
            r#"["inbox",{"module":"jira","screen":"list"}]"#,
        )
        .await
        .unwrap();
        let mut expected: BTreeSet<ScreenSwitch> = owners(ScreenId::Inbox)
            .into_iter()
            .map(|module| ScreenSwitch {
                module,
                screen: ScreenId::Inbox,
            })
            .collect();
        expected.insert(ScreenSwitch {
            module: ModuleId::Jira,
            screen: ScreenId::Issues,
        });
        assert_eq!(load_disabled(&pool).await.unwrap(), expected);
    }

    #[tokio::test]
    async fn unknown_entries_dropped_and_bad_json_falls_back_to_all_on() {
        let (_d, pool) = pool().await;
        db::save_setting(
            &pool,
            DISABLED_KEY,
            r#"[{"module":"slack","screen":"inbox"},"this-week","calendar","graph",3,{"module":"nope","screen":"list"},{"module":"linear","screen":"graph"},{"module":"linear"}]"#,
        )
        .await
        .unwrap();
        assert_eq!(
            load_disabled(&pool).await.unwrap(),
            BTreeSet::from([ScreenSwitch {
                module: ModuleId::Slack,
                screen: ScreenId::Inbox,
            }])
        );
        db::save_setting(&pool, DISABLED_KEY, "{nope")
            .await
            .unwrap();
        assert!(load_disabled(&pool).await.unwrap().is_empty());
    }
}
