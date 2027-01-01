//! Google Drive as a documentation source: the folder picker, adding a picked
//! folder as a Docs source, and syncing its documents into the docs cache.
//! Wrappers stay thin; the `_logic` fns take injected network closures.

use serde_json::Value;
use sqlx::SqlitePool;
use std::future::Future;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tauri::State;

use super::docs::DocsSyncResult;
use super::google::map_google_err;
use super::{AppState, CmdError};
use crate::db::docs::{self as ddb, DocFile};
use crate::db::google as google_db;
use crate::db::google_drive as gdrive_db;
use crate::google::client::paginate;
use crate::google::drive::{self, DriveItem, ItemKind, PickFolder, Root};
use crate::google::{valid_account_id, GoogleError, GoogleState};
use crate::modules::ModuleId;

/// `files.list`/`drives.list` pages read for the picker (100 entries each).
const MAX_PICK_PAGES: usize = 3;
const MAX_PICK_RESULTS: usize = 300;
const MAX_SEARCH_CHARS: usize = 100;

fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

// ---- Folder picker --------------------------------------------------------

/// The folders to choose from: with no `parent` and no `search`, the account's
/// shared drives and My Drive's top-level folders; with a `parent`
/// (`"folder/<id>"` or `"drive/<id>"`) its sub-folders; with a `search`, folders
/// whose name contains it. Bounded to a few pages.
pub async fn list_folders_logic<F, Fut>(
    parent: Option<String>,
    search: Option<String>,
    fetch: F,
) -> Result<Vec<PickFolder>, CmdError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let parent = match parent {
        Some(p) => Some(Root::parse(&p).ok_or(CmdError::InvalidInput)?),
        None => None,
    };
    let search = search
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if search
        .as_ref()
        .is_some_and(|s| s.chars().count() > MAX_SEARCH_CHARS)
    {
        return Err(CmdError::InvalidInput);
    }
    let mut out = Vec::new();
    if parent.is_none() && search.is_none() {
        let drives = paginate("drives", MAX_PICK_PAGES, |t| {
            fetch(drive::shared_drives_url(t.as_deref()))
        })
        .await
        .map_err(map_google_err)?;
        out.extend(drive::parse_pick_list(&drives.items, drive::pick_drive));
    }
    let folders = paginate("files", MAX_PICK_PAGES, |t| {
        fetch(drive::folders_url(
            parent.as_ref(),
            search.as_deref(),
            t.as_deref(),
        ))
    })
    .await
    .map_err(map_google_err)?;
    let mut found = drive::parse_pick_list(&folders.items, drive::pick_folder);
    found.sort_by_key(|f| f.name.to_lowercase());
    out.extend(found);
    out.truncate(MAX_PICK_RESULTS);
    Ok(out)
}

/// Resolve which Google Drive account to use for picker / add-source calls.
/// When `account_id` is omitted, succeeds only if exactly one account serves Drive.
pub async fn resolve_drive_account(
    pool: &SqlitePool,
    account_id: Option<&str>,
) -> Result<String, CmdError> {
    let assigned = google_db::accounts_for_service(pool, ModuleId::GoogleDrive)
        .await
        .map_err(|_| CmdError::Internal)?;
    match account_id {
        Some(id) => {
            if !valid_account_id(id) {
                return Err(CmdError::InvalidInput);
            }
            if assigned.iter().any(|a| a.id == id) {
                Ok(id.to_string())
            } else {
                Err(CmdError::GoogleNotConfigured)
            }
        }
        None => match assigned.as_slice() {
            [only] => Ok(only.id.clone()),
            [] => Err(CmdError::GoogleNotConfigured),
            _ => Err(CmdError::InvalidInput),
        },
    }
}

/// Add a picked folder (or shared drive) as a docs source after checking it
/// exists; the display name defaults to the folder's own name. If the source
/// already exists without a Google account (after sign-out), checks it again
/// and relinks it while keeping its name and position.
pub async fn add_drive_source_logic<F, Fut>(
    pool: &SqlitePool,
    account_id: &str,
    location: String,
    name: Option<String>,
    now: String,
    fetch: F,
) -> Result<ddb::DocsSource, CmdError>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let root = Root::parse(&location).ok_or(CmdError::InvalidInput)?;
    let location = root.location();
    let id = ddb::gdrive_source_id(&location);
    // Answer a linked duplicate locally, before spending a request on it. An
    // unlinked source (signed out earlier) is re-checked and relinked instead.
    let relink = match ddb::load_docs_source(pool, &id)
        .await
        .map_err(|_| CmdError::Internal)?
    {
        Some(existing) if existing.account_id.is_some() => {
            return Err(CmdError::DuplicateDocsSource);
        }
        Some(_) => true,
        None => false,
    };
    let meta = fetch(drive::root_meta_url(&root))
        .await
        .map_err(map_google_err)?;
    let found = drive::parse_root_name(&root, &meta).map_err(map_google_err)?;
    let saved = if relink {
        ddb::relink_gdrive_docs_source(pool, &id, account_id)
            .await
            .map_err(|_| CmdError::Internal)?
    } else {
        let label = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or(found);
        ddb::insert_gdrive_docs_source(pool, &label, &location, account_id, &now)
            .await
            .map_err(|_| CmdError::Internal)?
    };
    if !saved {
        return Err(CmdError::DuplicateDocsSource);
    }
    ddb::load_docs_source(pool, &id)
        .await
        .map_err(|_| CmdError::Internal)?
        .ok_or(CmdError::Internal)
}

// ---- Sync -----------------------------------------------------------------

/// Failures that only affect one document (it is skipped); anything else (auth,
/// network, rate limit) aborts the sync and keeps the previous cache.
fn skippable(e: &GoogleError) -> bool {
    matches!(
        e,
        GoogleError::Forbidden
            | GoogleError::NotFound
            | GoogleError::Malformed
            | GoogleError::Api(_)
    )
}

/// The cleaned text of one document, or `None` when Drive won't give it up.
/// A Google Doc is exported as Markdown, falling back to plain text.
/// Google Slides are exported as plain text only (no pictures).
async fn export_text<X, XF>(fetch: &X, item: &DriveItem) -> Result<Option<String>, GoogleError>
where
    X: Fn(String) -> XF,
    XF: Future<Output = Result<(String, bool), GoogleError>>,
{
    let attempt = match item.kind {
        ItemKind::Doc => match fetch(drive::export_url(&item.id, "text/markdown")).await {
            Err(e) if skippable(&e) => fetch(drive::export_url(&item.id, "text/plain")).await,
            other => other,
        },
        ItemKind::Slides => fetch(drive::export_url(&item.id, "text/plain")).await,
        ItemKind::Text if item.size.is_some_and(|s| s > drive::MAX_PLAIN_FILE_BYTES) => {
            return Ok(None)
        }
        _ => fetch(drive::media_url(&item.id)).await,
    };
    match attempt {
        Ok((raw, cut)) => Ok(Some(drive::finish_text(&raw, cut))),
        Err(e) if skippable(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Walk the source's folder and refresh its slice of the docs cache. Documents
/// whose Drive `modifiedTime` and `version` match what is cached are not
/// exported again. Nothing is written if the account changed mid-sync.
pub async fn sync_drive_logic<L, LF, X, XF>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    source: &ddb::DocsSource,
    now: String,
    list: L,
    fetch: X,
) -> Result<DocsSyncResult, CmdError>
where
    L: FnMut(String, Option<String>) -> LF,
    LF: Future<Output = Result<Value, GoogleError>>,
    X: Fn(String) -> XF,
    XF: Future<Output = Result<(String, bool), GoogleError>>,
{
    let root = source
        .location
        .as_deref()
        .and_then(Root::parse)
        .ok_or(CmdError::Internal)?;
    let gen0 = generation.load(Ordering::SeqCst);
    let tree = drive::walk(root.id(), list).await.map_err(map_google_err)?;
    let old = gdrive_db::load_stamps(pool, &source.id)
        .await
        .map_err(|_| CmdError::Internal)?;

    let mut files: Vec<DocFile> = Vec::new();
    let mut stamps: Vec<gdrive_db::DriveStamp> = Vec::new();
    for node in &tree.nodes {
        let item = &node.item;
        let mut file = DocFile {
            path: node.path.clone(),
            name: item.name.clone(),
            kind: "tree".into(),
            parent_path: node.parent_path.clone(),
            sha: item.modified_time.clone(),
            content: None,
        };
        if item.kind != ItemKind::Folder {
            let unchanged = !item.modified_time.is_empty()
                && old.get(&item.id).is_some_and(|s| {
                    s.path == node.path
                        && s.modified_time == item.modified_time
                        && s.version == item.version
                });
            let cached = if unchanged {
                ddb::load_doc_content(pool, &source.id, &node.path)
                    .await
                    .map_err(|_| CmdError::Internal)?
            } else {
                None
            };
            let text = match cached {
                Some(t) => t,
                None => match export_text(&fetch, item).await.map_err(map_google_err)? {
                    Some(t) => t,
                    None => continue,
                },
            };
            file.kind = "blob".into();
            file.content = Some(text);
            stamps.push(gdrive_db::DriveStamp {
                file_id: item.id.clone(),
                path: node.path.clone(),
                modified_time: item.modified_time.clone(),
                version: item.version.clone(),
                web_view_link: item.web_view_link.clone(),
            });
        }
        files.push(file);
    }
    // A skipped document can leave its folder empty: drop such folders.
    let live: std::collections::HashSet<&str> = files
        .iter()
        .filter(|f| f.kind == "blob")
        .flat_map(|f| f.path.match_indices('/').map(move |(i, _)| &f.path[..i]))
        .collect();
    let live: std::collections::HashSet<String> = live.into_iter().map(str::to_string).collect();
    files.retain(|f| f.kind == "blob" || live.contains(&f.path));

    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    let written = ddb::replace_docs(pool, &source.id, &files, &now, None, tree.truncated)
        .await
        .map_err(|_| CmdError::Internal)?;
    if !written {
        return Err(CmdError::DocsSourceNotFound); // removed while syncing
    }
    gdrive_db::replace_stamps(pool, &source.id, &stamps)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(DocsSyncResult {
        file_count: files.iter().filter(|f| f.kind == "blob").count() as i64,
        truncated: tree.truncated,
    })
}

/// Sync with the live Drive API using the source's own Google account handle.
/// Never uses another account's token. The caller holds `drive_lock`.
/// `on_file` gets the number of files fetched so far, after each one.
pub async fn sync_live(
    g: &GoogleState,
    pool: &SqlitePool,
    source: &ddb::DocsSource,
    on_file: &(dyn Fn(usize) + Send + Sync),
) -> Result<DocsSyncResult, CmdError> {
    let account_id = source
        .account_id
        .as_deref()
        .ok_or(CmdError::GoogleNotConfigured)?;
    let assigned = google_db::accounts_for_service(pool, ModuleId::GoogleDrive)
        .await
        .map_err(|_| CmdError::Internal)?;
    if !assigned.iter().any(|a| a.id == account_id) {
        return Err(CmdError::GoogleNotConfigured);
    }
    let handle = g.account(account_id);
    let root = source
        .location
        .as_deref()
        .and_then(Root::parse)
        .ok_or(CmdError::Internal)?;
    let fetched = AtomicUsize::new(0);
    sync_drive_logic(
        pool,
        &g.drive_generation,
        source,
        now_iso(),
        |parent, page| {
            let url = drive::children_url(&root, &parent, page.as_deref());
            let h = handle.clone();
            async move { h.get_json(&url).await }
        },
        |url| {
            let h = handle.clone();
            let fetched = &fetched;
            async move {
                let text = h.get_text(&url, drive::MAX_FETCH_BYTES).await?;
                on_file(fetched.fetch_add(1, Ordering::SeqCst) + 1);
                Ok(text)
            }
        },
    )
    .await
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn list_google_drive_folders(
    state: State<'_, AppState>,
    account_id: Option<String>,
    parent: Option<String>,
    search: Option<String>,
) -> Result<Vec<PickFolder>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleDrive)?;
    let aid = resolve_drive_account(&state.pool, account_id.as_deref()).await?;
    let handle = state.google.account(&aid);
    list_folders_logic(parent, search, |url| {
        let h = handle.clone();
        async move { h.get_json(&url).await }
    })
    .await
}

/// Add a picked Drive folder as a Docs source. Owned by Docs (sources are Docs
/// config) and also needs the Drive module, whose account checks the folder.
#[tauri::command]
pub async fn add_gdrive_docs_source(
    state: State<'_, AppState>,
    account_id: Option<String>,
    location: String,
    name: Option<String>,
) -> Result<ddb::DocsSource, CmdError> {
    state.require(crate::modules::ModuleId::Docs)?;
    state.require(crate::modules::ModuleId::GoogleDrive)?;
    let _g = state.google.drive_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleDrive)?;
    let aid = resolve_drive_account(&state.pool, account_id.as_deref()).await?;
    let handle = state.google.account(&aid);
    add_drive_source_logic(
        &state.pool,
        &aid,
        location,
        name,
        now_iso(),
        |url| async move { handle.get_json(&url).await },
    )
    .await
}

/// Where a cached Drive document opens in Google (`None` for a folder).
#[tauri::command]
pub async fn get_gdrive_doc_link(
    state: State<'_, AppState>,
    source_id: String,
    path: String,
) -> Result<Option<String>, CmdError> {
    state.require(crate::modules::ModuleId::Docs)?;
    gdrive_db::load_web_link(&state.pool, &source_id, &path)
        .await
        .map_err(|_| CmdError::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::docs::DocsSourceKind;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::HashMap;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    async fn source(pool: &SqlitePool) -> ddb::DocsSource {
        google_db::upsert_account(pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        add_drive_source_logic(
            pool,
            "a1",
            "folder/root".into(),
            None,
            "now".into(),
            |_| async { Ok(json!({"id":"root","name":"Handbook","mimeType":drive::FOLDER_MIME})) },
        )
        .await
        .unwrap()
    }

    fn doc(id: &str, modified: &str) -> Value {
        json!({"id":id,"name":format!("Doc {id}"),"mimeType":drive::DOC_MIME,
               "modifiedTime":modified,"version":"1",
               "webViewLink":format!("https://docs.google.com/document/d/{id}/edit")})
    }

    fn pages(map: Vec<(&'static str, Vec<Value>)>) -> HashMap<String, Value> {
        map.into_iter()
            .map(|(k, v)| (k.to_string(), json!({ "files": v })))
            .collect()
    }

    /// Runs one sync over `tree`; `exports` maps a file id to its Markdown (a
    /// missing id fails the markdown export with a 400) and counts fetches.
    async fn run(
        pool: &SqlitePool,
        source: &ddb::DocsSource,
        gen: &AtomicU64,
        tree: &HashMap<String, Value>,
        exports: &HashMap<&str, &str>,
        fetched: &RefCell<Vec<String>>,
    ) -> Result<DocsSyncResult, CmdError> {
        sync_drive_logic(
            pool,
            gen,
            source,
            "now".into(),
            |parent, _| {
                let v = tree.get(&parent).cloned().unwrap_or(json!({}));
                async move { Ok(v) }
            },
            |url| {
                fetched.borrow_mut().push(url.clone());
                let id = url.split('/').nth(6).unwrap_or("").to_string();
                let md = url.contains("text%2Fmarkdown");
                let plain = url.contains("text%2Fplain");
                let body = exports.get(id.as_str()).map(|s| s.to_string());
                async move {
                    match (body, md, plain) {
                        (Some(b), true, _) | (Some(b), _, false) => Ok((b, false)),
                        (Some(_), false, true) => Ok(("plain fallback".to_string(), false)),
                        (None, _, _) => Err(GoogleError::Forbidden),
                    }
                }
            },
        )
        .await
    }

    #[tokio::test]
    async fn adding_a_folder_checks_it_names_it_and_refuses_duplicates() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        assert_eq!(s.id, "gdrive:folder/root");
        assert_eq!(s.kind, DocsSourceKind::Gdrive);
        assert_eq!(s.name, "Handbook");
        assert_eq!(s.account_id.as_deref(), Some("a1"));
        assert_eq!(s.account_email.as_deref(), Some("me@corp.example"));
        assert_eq!(
            s.url.as_deref(),
            Some("https://drive.google.com/drive/folders/root?authuser=me%40corp.example")
        );
        let again = add_drive_source_logic(
            &pool,
            "a1",
            "folder/root".into(),
            None,
            "n".into(),
            |_| async { unreachable!("a duplicate costs no request") },
        )
        .await;
        assert!(matches!(again, Err(CmdError::DuplicateDocsSource)));
        let bad = add_drive_source_logic(
            &pool,
            "a1",
            "folder/a b".into(),
            None,
            "n".into(),
            |_| async { unreachable!() },
        )
        .await;
        assert!(matches!(bad, Err(CmdError::InvalidInput)));
        let bin = add_drive_source_logic(
            &pool,
            "a1",
            "folder/x".into(),
            None,
            "n".into(),
            |_| async {
                Ok(json!({"id":"x","name":"Old","mimeType":drive::FOLDER_MIME,"trashed":true}))
            },
        )
        .await;
        assert!(matches!(bin, Err(CmdError::GoogleApi)));
        let named = add_drive_source_logic(
            &pool,
            "a1",
            "drive/D1".into(),
            Some(" Team ".into()),
            "n".into(),
            |_| async { Ok(json!({"id":"D1","name":"Shared"})) },
        )
        .await
        .unwrap();
        assert_eq!(named.name, "Team");
    }

    #[tokio::test]
    async fn readding_an_unlinked_folder_links_it_and_keeps_its_name() {
        let (_d, pool) = pool().await;
        google_db::upsert_account(&pool, "a1", Some("old@corp.example"), &[], "t1")
            .await
            .unwrap();
        let initial = add_drive_source_logic(
            &pool,
            "a1",
            "folder/root".into(),
            Some("My Handbook".into()),
            "now".into(),
            |_| async { Ok(json!({"id":"root","name":"Handbook","mimeType":drive::FOLDER_MIME})) },
        )
        .await
        .unwrap();
        assert_eq!(initial.name, "My Handbook");

        ddb::wipe_gdrive_cache_for_account(&pool, "a1", true)
            .await
            .unwrap();
        assert_eq!(
            ddb::load_docs_source(&pool, &initial.id)
                .await
                .unwrap()
                .unwrap()
                .account_id,
            None
        );

        ddb::insert_local_docs_source(&pool, "Notes", "/notes", "now")
            .await
            .unwrap();
        google_db::upsert_account(&pool, "a2", Some("new@corp.example"), &[], "t2")
            .await
            .unwrap();

        let relinked = add_drive_source_logic(
            &pool,
            "a2",
            "folder/root".into(),
            Some("Ignored Name".into()),
            "later".into(),
            |_| async { Ok(json!({"id":"root","name":"Renamed","mimeType":drive::FOLDER_MIME})) },
        )
        .await
        .unwrap();
        assert_eq!(relinked.id, initial.id);
        assert_eq!(relinked.name, "My Handbook");
        assert_eq!(relinked.account_id.as_deref(), Some("a2"));
        assert_eq!(relinked.account_email.as_deref(), Some("new@corp.example"));

        let ordered = ddb::list_docs_sources(&pool).await.unwrap();
        assert_eq!(ordered[0].id, initial.id);
        assert_eq!(ordered[1].id, "local:/notes");

        let dup = add_drive_source_logic(
            &pool,
            "a2",
            "folder/root".into(),
            None,
            "again".into(),
            |_| async { unreachable!("a linked duplicate costs no request") },
        )
        .await;
        assert!(matches!(dup, Err(CmdError::DuplicateDocsSource)));
    }

    #[tokio::test]
    async fn sync_exports_documents_into_the_docs_cache() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let tree = pages(vec![
            (
                "root",
                vec![
                    json!({"id":"A","name":"Specs","mimeType":drive::FOLDER_MIME}),
                    doc("d1", "t1"),
                ],
            ),
            ("A", vec![doc("d2", "t1")]),
        ]);
        let exports = HashMap::from([("d1", "# One"), ("d2", "# Two")]);
        let fetched = RefCell::new(Vec::new());
        let r = run(&pool, &s, &AtomicU64::new(0), &tree, &exports, &fetched)
            .await
            .unwrap();
        assert_eq!((r.file_count, r.truncated), (2, false));
        let nodes = ddb::list_docs(&pool, &s.id).await.unwrap();
        let rows: Vec<(&str, &str, &str)> = nodes
            .iter()
            .map(|n| (n.path.as_str(), n.name.as_str(), n.kind.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("A", "Specs", "tree"),
                ("d1", "Doc d1", "blob"),
                ("A/d2", "Doc d2", "blob")
            ]
        );
        assert_eq!(
            ddb::load_doc_content(&pool, &s.id, "A/d2")
                .await
                .unwrap()
                .as_deref(),
            Some("# Two\n")
        );
        assert_eq!(
            gdrive_db::load_web_link(&pool, &s.id, "d1")
                .await
                .unwrap()
                .as_deref(),
            Some("https://docs.google.com/document/d/d1/edit?authuser=me%40corp.example")
        );
        assert_eq!(
            gdrive_db::load_web_link(&pool, &s.id, "A").await.unwrap(),
            None
        );
        let meta = ddb::list_docs_sources(&pool).await.unwrap();
        assert_eq!(meta[0].file_count, 2);
    }

    #[tokio::test]
    async fn a_refresh_only_re_exports_documents_whose_modified_time_moved() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let gen = AtomicU64::new(0);
        let exports = HashMap::from([("d1", "old"), ("d2", "same")]);
        let tree = pages(vec![("root", vec![doc("d1", "t1"), doc("d2", "t1")])]);
        run(&pool, &s, &gen, &tree, &exports, &RefCell::new(Vec::new()))
            .await
            .unwrap();

        // Nothing changed: no document is fetched again.
        let fetched = RefCell::new(Vec::new());
        run(&pool, &s, &gen, &tree, &HashMap::new(), &fetched)
            .await
            .unwrap();
        assert!(fetched.borrow().is_empty(), "{:?}", fetched.borrow());
        assert_eq!(
            ddb::load_doc_content(&pool, &s.id, "d1")
                .await
                .unwrap()
                .as_deref(),
            Some("old\n")
        );

        // d1 changed upstream: only it is exported again; d2 keeps its cache.
        let tree = pages(vec![("root", vec![doc("d1", "t2"), doc("d2", "t1")])]);
        let exports = HashMap::from([("d1", "new")]);
        let fetched = RefCell::new(Vec::new());
        run(&pool, &s, &gen, &tree, &exports, &fetched)
            .await
            .unwrap();
        assert_eq!(fetched.borrow().len(), 1);
        assert!(fetched.borrow()[0].contains("/files/d1/export"));
        assert_eq!(
            ddb::load_doc_content(&pool, &s.id, "d1")
                .await
                .unwrap()
                .as_deref(),
            Some("new\n")
        );
        assert_eq!(
            ddb::load_doc_content(&pool, &s.id, "d2")
                .await
                .unwrap()
                .as_deref(),
            Some("same\n")
        );

        // A document deleted in Drive leaves the cache.
        let tree = pages(vec![("root", vec![doc("d2", "t1")])]);
        run(
            &pool,
            &s,
            &gen,
            &tree,
            &HashMap::new(),
            &RefCell::new(Vec::new()),
        )
        .await
        .unwrap();
        assert_eq!(ddb::list_docs(&pool, &s.id).await.unwrap().len(), 1);
        assert_eq!(gdrive_db::load_stamps(&pool, &s.id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn markdown_export_falls_back_to_plain_text() {
        let item = |kind| DriveItem {
            id: "d1".into(),
            name: "n".into(),
            kind,
            modified_time: "t".into(),
            version: "1".into(),
            size: None,
            web_view_link: None,
        };
        let fetch = |url: String| async move {
            if url.contains("text%2Fmarkdown") {
                Err(GoogleError::Api(400))
            } else {
                Ok(("plain text".to_string(), false))
            }
        };
        assert_eq!(
            export_text(&fetch, &item(ItemKind::Doc))
                .await
                .unwrap()
                .as_deref(),
            Some("plain text\n")
        );
        // Both formats refused: the document is skipped, not the sync.
        let refuse = |_: String| async { Err::<(String, bool), _>(GoogleError::Forbidden) };
        assert_eq!(export_text(&refuse, &item(ItemKind::Doc)).await, Ok(None));
        // A dead grant is not a per-document failure.
        let dead = |_: String| async { Err::<(String, bool), _>(GoogleError::Auth) };
        assert_eq!(
            export_text(&dead, &item(ItemKind::Doc)).await,
            Err(GoogleError::Auth)
        );
        // Oversized plain files are not downloaded.
        let mut big = item(ItemKind::Text);
        big.size = Some(drive::MAX_PLAIN_FILE_BYTES + 1);
        assert_eq!(export_text(&refuse, &big).await, Ok(None));
    }

    #[tokio::test]
    async fn slides_export_as_plain_text_only() {
        let slide = DriveItem {
            id: "p1".into(),
            name: "Deck".into(),
            kind: ItemKind::Slides,
            modified_time: "t".into(),
            version: "1".into(),
            size: None,
            web_view_link: None,
        };
        let seen = RefCell::new(Vec::new());
        let fetch = |url: String| {
            seen.borrow_mut().push(url);
            async { Ok(("slide text".to_string(), false)) }
        };
        assert_eq!(
            export_text(&fetch, &slide).await.unwrap().as_deref(),
            Some("slide text\n")
        );
        assert_eq!(*seen.borrow(), [drive::export_url("p1", "text/plain")]);
        assert!(!seen.borrow().iter().any(|u| u.contains("text%2Fmarkdown")));

        let refused = RefCell::new(Vec::new());
        let refuse = |url: String| {
            refused.borrow_mut().push(url);
            async { Err::<(String, bool), _>(GoogleError::Forbidden) }
        };
        assert_eq!(export_text(&refuse, &slide).await, Ok(None));
        assert_eq!(*refused.borrow(), [drive::export_url("p1", "text/plain")]);
        assert!(!refused
            .borrow()
            .iter()
            .any(|u| u.contains("text%2Fmarkdown")));
    }

    #[tokio::test]
    async fn an_unexportable_document_is_skipped_and_its_empty_folder_dropped() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let tree = pages(vec![
            (
                "root",
                vec![
                    json!({"id":"A","name":"Locked","mimeType":drive::FOLDER_MIME}),
                    doc("d1", "t"),
                ],
            ),
            ("A", vec![doc("d2", "t")]),
        ]);
        let exports = HashMap::from([("d1", "ok")]); // d2 is refused
        let r = run(
            &pool,
            &s,
            &AtomicU64::new(0),
            &tree,
            &exports,
            &RefCell::new(Vec::new()),
        )
        .await
        .unwrap();
        assert_eq!(r.file_count, 1);
        let paths: Vec<String> = ddb::list_docs(&pool, &s.id)
            .await
            .unwrap()
            .into_iter()
            .map(|n| n.path)
            .collect();
        assert_eq!(paths, ["d1"]);
    }

    #[tokio::test]
    async fn a_sync_that_loses_the_account_mid_flight_writes_nothing() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let gen = AtomicU64::new(0);
        let tree = pages(vec![("root", vec![doc("d1", "t")])]);
        let r = sync_drive_logic(
            &pool,
            &gen,
            &s,
            "now".into(),
            |parent, _| {
                let v = tree.get(&parent).cloned().unwrap_or(json!({}));
                gen.fetch_add(1, Ordering::SeqCst); // sign-out while listing
                async move { Ok(v) }
            },
            |_| async { Ok(("x".to_string(), false)) },
        )
        .await;
        assert!(matches!(r, Err(CmdError::WorkspaceChanged)));
        assert!(ddb::list_docs(&pool, &s.id).await.unwrap().is_empty());
        assert!(gdrive_db::load_stamps(&pool, &s.id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn wiping_the_drive_cache_clears_documents_and_the_search_index_only_for_drive() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let gh = "acme/docs@main";
        assert!(
            ddb::insert_docs_source(&pool, "Docs", "acme", "docs", "main", "now")
                .await
                .unwrap()
        );
        let tree = pages(vec![("root", vec![doc("d1", "t")])]);
        run(
            &pool,
            &s,
            &AtomicU64::new(0),
            &tree,
            &HashMap::from([("d1", "hello")]),
            &RefCell::new(Vec::new()),
        )
        .await
        .unwrap();
        let file = |p: &str| DocFile {
            path: p.into(),
            name: p.into(),
            kind: "blob".into(),
            parent_path: "".into(),
            sha: "s".into(),
            content: Some("x".into()),
        };
        ddb::replace_docs(&pool, gh, &[file("README.md")], "now", None, false)
            .await
            .unwrap();
        for id in [s.id.as_str(), gh] {
            sqlx::query("INSERT INTO doc_indexed_files (source_id, path, content_hash, indexed_at) VALUES (?1, 'p', 'h', 'now')")
                .bind(id).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO doc_chunks (source_id, path, title, heading_path, start_line, content) VALUES (?1, 'p', 't', '', 1, 'c')")
                .bind(id).execute(&pool).await.unwrap();
        }
        ddb::wipe_gdrive_cache(&pool).await.unwrap();
        assert!(ddb::list_docs(&pool, &s.id).await.unwrap().is_empty());
        assert!(gdrive_db::load_stamps(&pool, &s.id)
            .await
            .unwrap()
            .is_empty());
        let count = |table: &'static str, id: String| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(&format!(
                    "SELECT COUNT(*) FROM {table} WHERE source_id = ?1"
                ))
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        for table in ["doc_chunks", "doc_indexed_files"] {
            assert_eq!(count(table, s.id.clone()).await, 0, "{table}");
            assert_eq!(count(table, gh.to_string()).await, 1, "{table}");
        }
        assert_eq!(ddb::list_docs(&pool, gh).await.unwrap().len(), 1);
        // The picked folder itself stays configured.
        assert_eq!(ddb::list_docs_sources(&pool).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn removing_a_source_removes_its_export_stamps() {
        let (_d, pool) = pool().await;
        let s = source(&pool).await;
        let tree = pages(vec![("root", vec![doc("d1", "t")])]);
        run(
            &pool,
            &s,
            &AtomicU64::new(0),
            &tree,
            &HashMap::from([("d1", "x")]),
            &RefCell::new(Vec::new()),
        )
        .await
        .unwrap();
        assert!(ddb::remove_docs_source(&pool, &s.id).await.unwrap());
        assert!(gdrive_db::load_stamps(&pool, &s.id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn the_picker_lists_shared_drives_then_folders_and_validates_input() {
        let urls = RefCell::new(Vec::new());
        let fetch = |url: String| {
            urls.borrow_mut().push(url.clone());
            let v = if url.contains("/drives?") {
                json!({"drives":[{"id":"D1","name":"Team"}]})
            } else {
                json!({"files":[{"id":"f2","name":"beta"},{"id":"f1","name":"Alpha"}]})
            };
            async move { Ok(v) }
        };
        let top = list_folders_logic(None, None, fetch).await.unwrap();
        let rows: Vec<(&str, &str)> = top
            .iter()
            .map(|f| (f.location.as_str(), f.name.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("drive/D1", "Team"),
                ("folder/f1", "Alpha"),
                ("folder/f2", "beta")
            ]
        );
        assert_eq!(urls.borrow().len(), 2);

        let inside = list_folders_logic(Some("drive/D1".into()), None, |url: String| {
            assert!(url.contains("driveId=D1"));
            async { Ok(json!({"files":[]})) }
        })
        .await
        .unwrap();
        assert!(inside.is_empty());

        let no_fetch = |_: String| async { Ok::<_, GoogleError>(json!({})) };
        assert!(matches!(
            list_folders_logic(Some("nope/x y".into()), None, no_fetch).await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            list_folders_logic(None, Some("x".repeat(101)), no_fetch).await,
            Err(CmdError::InvalidInput)
        ));
    }

    #[tokio::test]
    async fn resolve_drive_account_requires_explicit_id_when_multiple_accounts_serve_drive() {
        let (_d, pool) = pool().await;
        assert!(matches!(
            resolve_drive_account(&pool, None).await,
            Err(CmdError::GoogleNotConfigured)
        ));
        google_db::upsert_account(&pool, "a1", Some("one@corp.example"), &[], "t")
            .await
            .unwrap();
        google_db::assign_service(&pool, "a1", ModuleId::GoogleDrive)
            .await
            .unwrap();
        assert_eq!(resolve_drive_account(&pool, None).await.unwrap(), "a1");
        google_db::upsert_account(&pool, "a2", Some("two@corp.example"), &[], "t")
            .await
            .unwrap();
        google_db::assign_service(&pool, "a2", ModuleId::GoogleDrive)
            .await
            .unwrap();
        assert!(matches!(
            resolve_drive_account(&pool, None).await,
            Err(CmdError::InvalidInput)
        ));
        assert_eq!(
            resolve_drive_account(&pool, Some("a2")).await.unwrap(),
            "a2"
        );
        assert!(matches!(
            resolve_drive_account(&pool, Some("unknown")).await,
            Err(CmdError::GoogleNotConfigured)
        ));
    }
}
