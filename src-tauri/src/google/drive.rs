//! Google Drive as a documentation source: request URLs, `files.list` parsing,
//! the bounded folder walk, and export-text cleanup. Pure functions and a walker
//! over an injected `list` call; the network lives in `commands::google_drive`.

use std::collections::HashSet;
use std::future::Future;

use serde_json::Value;

use super::client::{cap_text, paginate};
use super::GoogleError;

const API: &str = "https://www.googleapis.com/drive/v3";

pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const DOC_MIME: &str = "application/vnd.google-apps.document";
pub const SLIDES_MIME: &str = "application/vnd.google-apps.presentation";

/// Folders below the picked root that are walked (the root is depth 0).
pub const MAX_DEPTH: usize = 6;
/// Folders listed per source.
pub const MAX_FOLDERS: usize = 200;
/// Documents kept per source.
pub const MAX_FILES: usize = 500;
/// `files.list` pages read per folder (1000 entries each).
const MAX_LIST_PAGES: usize = 5;
/// Largest response read from an export or download.
pub const MAX_FETCH_BYTES: usize = 8 * 1024 * 1024;
/// Largest text cached per document.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// Plain files bigger than this are not downloaded.
pub const MAX_PLAIN_FILE_BYTES: u64 = 2 * 1024 * 1024;

fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// What a source is rooted at: a folder, or a whole shared drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    Folder(String),
    Drive(String),
}

impl Root {
    /// Parse `"folder/<id>"` or `"drive/<id>"` (ids validated so they cannot
    /// smuggle query syntax into an API URL).
    pub fn parse(location: &str) -> Option<Self> {
        let (kind, id) = location.split_once('/')?;
        if !is_id(id) {
            return None;
        }
        match kind {
            "folder" => Some(Self::Folder(id.to_string())),
            "drive" => Some(Self::Drive(id.to_string())),
            _ => None,
        }
    }

    /// The form stored in `docs_sources.location`.
    pub fn location(&self) -> String {
        match self {
            Self::Folder(id) => format!("folder/{id}"),
            Self::Drive(id) => format!("drive/{id}"),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Folder(id) | Self::Drive(id) => id,
        }
    }

    /// The folder in Drive's web app, with `authuser` when the account email is known.
    pub fn web_url(&self, email: Option<&str>) -> String {
        super::with_authuser(
            &format!("https://drive.google.com/drive/folders/{}", self.id()),
            email,
        )
    }
}

/// Quote a value for a Drive `q` string literal.
fn q_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn url_with(path: &[&str], params: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse(API).expect("valid");
    url.path_segments_mut().expect("has path").extend(path);
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    url.to_string()
}

/// `files.list` params shared by every listing: search every drive the account
/// can see, or only the picked shared drive.
fn list_url(
    root: Option<&Root>,
    q: &str,
    fields: &str,
    page_size: &str,
    page: Option<&str>,
) -> String {
    let mut params = vec![
        ("q", q),
        ("fields", fields),
        ("pageSize", page_size),
        ("orderBy", "folder,name"),
        ("supportsAllDrives", "true"),
        ("includeItemsFromAllDrives", "true"),
    ];
    match root {
        Some(Root::Drive(id)) => {
            params.push(("corpora", "drive"));
            params.push(("driveId", id.as_str()));
        }
        _ => params.push(("corpora", "allDrives")),
    }
    if let Some(p) = page {
        params.push(("pageToken", p));
    }
    url_with(&["files"], &params)
}

const ITEM_FIELDS: &str =
    "nextPageToken,files(id,name,mimeType,modifiedTime,version,size,webViewLink)";

/// The folders and documents directly inside `parent`.
pub fn children_url(root: &Root, parent: &str, page: Option<&str>) -> String {
    let q = format!(
        "{} in parents and trashed=false and (mimeType='{FOLDER_MIME}' or mimeType='{DOC_MIME}' \
         or mimeType='{SLIDES_MIME}' or mimeType='text/markdown' or mimeType='text/plain')",
        q_quote(parent)
    );
    list_url(Some(root), &q, ITEM_FIELDS, "1000", page)
}

const FOLDER_FIELDS: &str = "nextPageToken,files(id,name)";

/// The folder picker's listing: sub-folders of `parent` (My Drive's top level
/// when `None`), or every folder whose name contains `search`.
pub fn folders_url(parent: Option<&Root>, search: Option<&str>, page: Option<&str>) -> String {
    let base = format!("mimeType='{FOLDER_MIME}' and trashed=false");
    let q = match (search, parent) {
        (Some(s), _) => format!("{base} and name contains {}", q_quote(s)),
        (None, Some(p)) => format!("{base} and {} in parents", q_quote(p.id())),
        (None, None) => format!("{base} and 'root' in parents"),
    };
    // A search spans every drive; browsing stays inside the parent's drive.
    let root = if search.is_some() { None } else { parent };
    list_url(root, &q, FOLDER_FIELDS, "100", page)
}

/// The shared drives the account can open.
pub fn shared_drives_url(page: Option<&str>) -> String {
    let mut params = vec![
        ("pageSize", "100"),
        ("fields", "nextPageToken,drives(id,name)"),
    ];
    if let Some(p) = page {
        params.push(("pageToken", p));
    }
    url_with(&["drives"], &params)
}

/// Metadata used to check that a pasted/picked root exists before adding it.
pub fn root_meta_url(root: &Root) -> String {
    match root {
        Root::Folder(id) => url_with(
            &["files", id.as_str()],
            &[
                ("fields", "id,name,mimeType,trashed"),
                ("supportsAllDrives", "true"),
            ],
        ),
        Root::Drive(id) => url_with(&["drives", id.as_str()], &[("fields", "id,name")]),
    }
}

/// Export a Google Doc as `mime` (`text/markdown`, `text/plain`).
pub fn export_url(file_id: &str, mime: &str) -> String {
    url_with(&["files", file_id, "export"], &[("mimeType", mime)])
}

/// Download a plain file's bytes.
pub fn media_url(file_id: &str) -> String {
    url_with(
        &["files", file_id],
        &[("alt", "media"), ("supportsAllDrives", "true")],
    )
}

/// The root's name from its metadata; a folder in the bin, or anything that is
/// not a folder, is refused.
pub fn parse_root_name(root: &Root, v: &Value) -> Result<String, GoogleError> {
    if v.get("id").and_then(|i| i.as_str()) != Some(root.id()) {
        return Err(GoogleError::Malformed);
    }
    if matches!(root, Root::Folder(_)) {
        let mime = v.get("mimeType").and_then(|m| m.as_str());
        let trashed = v.get("trashed").and_then(|t| t.as_bool()).unwrap_or(false);
        if mime != Some(FOLDER_MIME) || trashed {
            return Err(GoogleError::NotFound);
        }
    }
    Ok(v.get("name")
        .and_then(|n| n.as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or("Untitled")
        .to_string())
}

/// A pickable folder or shared drive.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PickFolder {
    /// `"folder/<id>"` or `"drive/<id>"`: the form `Root::parse` takes.
    pub location: String,
    pub name: String,
}

/// Folders (or shared drives, per `make`) out of a `files`/`drives` page's items.
pub fn parse_pick_list(items: &[Value], make: fn(String) -> Root) -> Vec<PickFolder> {
    items
        .iter()
        .filter_map(|i| {
            let id = i.get("id")?.as_str().filter(|s| is_id(s))?;
            let name = i
                .get("name")?
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty())?;
            Some(PickFolder {
                location: make(id.to_string()).location(),
                name: name.to_string(),
            })
        })
        .collect()
}

pub fn pick_folder(id: String) -> Root {
    Root::Folder(id)
}

pub fn pick_drive(id: String) -> Root {
    Root::Drive(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Folder,
    /// A Google Doc, exported to Markdown (or plain text).
    Doc,
    /// A Google Slides deck, exported as plain text (no images).
    Slides,
    /// A Markdown or plain-text file, downloaded as is.
    Text,
}

/// One entry of a `files.list` response, validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveItem {
    pub id: String,
    pub name: String,
    pub kind: ItemKind,
    pub modified_time: String,
    /// Drive's version counter ('' when absent).
    pub version: String,
    pub size: Option<u64>,
    /// An https `*.google.com` link, or `None`.
    pub web_view_link: Option<String>,
}

/// Only https links on a Google host may be opened from a Drive listing.
pub fn safe_web_link(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    let host = url.host_str()?;
    (url.scheme() == "https" && (host == "google.com" || host.ends_with(".google.com")))
        .then(|| url.to_string())
}

fn kind_of(mime: &str) -> Option<ItemKind> {
    match mime {
        FOLDER_MIME => Some(ItemKind::Folder),
        DOC_MIME => Some(ItemKind::Doc),
        SLIDES_MIME => Some(ItemKind::Slides),
        "text/markdown" | "text/x-markdown" | "text/plain" => Some(ItemKind::Text),
        _ => None,
    }
}

/// Folders and exportable documents out of `files.list` items; anything else
/// (sheets, shortcuts, entries without a safe id) is dropped.
pub fn parse_items(items: &[Value]) -> Vec<DriveItem> {
    let text = |v: &Value, k: &str| v.get(k).and_then(|s| s.as_str()).map(str::to_string);
    items
        .iter()
        .filter_map(|i| {
            let id = text(i, "id").filter(|s| is_id(s))?;
            let kind = kind_of(&text(i, "mimeType")?)?;
            let name = text(i, "name")
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Untitled".into());
            Some(DriveItem {
                id,
                name,
                kind,
                modified_time: text(i, "modifiedTime").unwrap_or_default(),
                version: text(i, "version").unwrap_or_default(),
                size: text(i, "size").and_then(|s| s.parse().ok()),
                web_view_link: text(i, "webViewLink").and_then(|l| safe_web_link(&l)),
            })
        })
        .collect()
}

/// An item with its place in the tree (`path` is the chain of Drive ids).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub item: DriveItem,
    pub path: String,
    pub parent_path: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tree {
    /// Breadth-first: a folder always precedes its contents. Folders without any
    /// document below them are left out.
    pub nodes: Vec<TreeNode>,
    /// A cap (depth, folders, documents, pages) cut the walk short.
    pub truncated: bool,
}

/// Walk the folders below `root_id` breadth-first within the depth, folder and
/// document caps. `list(parent_id, page_token)` returns one `files.list` page.
pub async fn walk<F, Fut>(root_id: &str, mut list: F) -> Result<Tree, GoogleError>
where
    F: FnMut(String, Option<String>) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let mut tree = Tree::default();
    let mut seen: HashSet<String> = HashSet::from([root_id.to_string()]);
    let mut queue =
        std::collections::VecDeque::from([(root_id.to_string(), String::new(), 0usize)]);
    let mut folders = 0usize;
    let mut files = 0usize;
    while let Some((id, prefix, depth)) = queue.pop_front() {
        folders += 1;
        let paged = paginate("files", MAX_LIST_PAGES, |t| list(id.clone(), t)).await?;
        tree.truncated |= paged.truncated;
        for item in parse_items(&paged.items) {
            let path = if prefix.is_empty() {
                item.id.clone()
            } else {
                format!("{prefix}/{}", item.id)
            };
            if item.kind == ItemKind::Folder {
                // Count queued folders too, so the cap bounds the requests made.
                if depth >= MAX_DEPTH || folders + queue.len() >= MAX_FOLDERS {
                    tree.truncated = true;
                } else if seen.insert(item.id.clone()) {
                    queue.push_back((item.id.clone(), path.clone(), depth + 1));
                    tree.nodes.push(TreeNode {
                        item,
                        path,
                        parent_path: prefix.clone(),
                    });
                }
            } else if files >= MAX_FILES {
                tree.truncated = true;
            } else {
                files += 1;
                tree.nodes.push(TreeNode {
                    item,
                    path,
                    parent_path: prefix.clone(),
                });
            }
        }
    }
    let keep: HashSet<&str> = tree
        .nodes
        .iter()
        .filter(|n| n.item.kind != ItemKind::Folder)
        .flat_map(|n| n.path.match_indices('/').map(move |(i, _)| &n.path[..i]))
        .collect();
    let keep: HashSet<String> = keep.into_iter().map(str::to_string).collect();
    tree.nodes
        .retain(|n| n.item.kind != ItemKind::Folder || keep.contains(&n.path));
    Ok(tree)
}

/// Clean an export for caching: drop the base64 image definitions Google's
/// Markdown export appends (megabytes of noise that would also be indexed), then
/// cap the size.
pub fn finish_text(raw: &str, fetch_cut: bool) -> String {
    let mut text = String::with_capacity(raw.len().min(MAX_TEXT_BYTES * 2));
    for line in raw.lines() {
        let t = line.trim_start();
        if t.starts_with('[') && (t.contains("]: <data:") || t.contains("]: data:")) {
            continue;
        }
        text.push_str(line);
        text.push('\n');
    }
    let (mut text, cut) = cap_text(text, MAX_TEXT_BYTES);
    if cut || fetch_cut {
        text.push_str("\n\n_This document is longer than Astryn keeps; open it in Google Docs for the rest._\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn roots_round_trip_and_reject_unsafe_ids() {
        let f = Root::Folder("1AbC_d-e".into());
        assert_eq!(Root::parse(&f.location()), Some(f.clone()));
        assert_eq!(
            Root::parse("drive/0ABCdef"),
            Some(Root::Drive("0ABCdef".into()))
        );
        for bad in [
            "",
            "folder",
            "folder/",
            "file/abc",
            "folder/a b",
            "folder/a'b",
            "folder/a/b",
            "folder/a%2F",
        ] {
            assert_eq!(Root::parse(bad), None, "{bad}");
        }
        assert_eq!(
            f.web_url(None),
            "https://drive.google.com/drive/folders/1AbC_d-e"
        );
        assert_eq!(
            f.web_url(Some("me@corp.example")),
            "https://drive.google.com/drive/folders/1AbC_d-e?authuser=me%40corp.example"
        );
    }

    #[test]
    fn list_urls_search_every_drive_and_quote_names() {
        let url = children_url(&Root::Folder("F1".into()), "F1", Some("tok"));
        assert!(url.starts_with("https://www.googleapis.com/drive/v3/files?"));
        for part in [
            "supportsAllDrives=true",
            "includeItemsFromAllDrives=true",
            "corpora=allDrives",
            "pageToken=tok",
            "pageSize=1000",
        ] {
            assert!(url.contains(part), "{part} in {url}");
        }
        assert!(url.contains("%27F1%27+in+parents"));
        assert!(
            url.contains("mimeType%3D%27application%2Fvnd.google-apps.presentation%27"),
            "{url}"
        );
        let drive = children_url(&Root::Drive("D1".into()), "D1", None);
        assert!(drive.contains("corpora=drive") && drive.contains("driveId=D1"));
        // A name with a quote and a backslash is escaped inside the q literal.
        let search = folders_url(None, Some(r"it's a\b"), None);
        assert!(
            search.contains("name+contains+%27it%5C%27s+a%5C%5Cb%27"),
            "{search}"
        );
        assert!(!search.contains("presentation"), "{search}");
        let top = folders_url(None, None, None);
        assert!(top.contains("%27root%27+in+parents"));
        assert!(!top.contains("presentation"), "{top}");
    }

    #[test]
    fn export_and_media_urls_are_google_api_urls() {
        let e = export_url("abc", "text/markdown");
        assert_eq!(
            e,
            "https://www.googleapis.com/drive/v3/files/abc/export?mimeType=text%2Fmarkdown"
        );
        assert!(media_url("abc").contains("alt=media"));
        assert!(crate::google::client::is_google_api_url(&e));
    }

    #[test]
    fn parses_files_list_items_and_drops_the_rest() {
        let items = vec![
            json!({"id":"d1","name":"Handbook","mimeType":DOC_MIME,"modifiedTime":"2026-01-02T03:04:05.000Z",
                   "version":"42","webViewLink":"https://docs.google.com/document/d/d1/edit"}),
            json!({"id":"p1","name":"Deck","mimeType":SLIDES_MIME,"modifiedTime":"2026-01-02T03:04:05.000Z",
                   "version":"7","webViewLink":"https://docs.google.com/presentation/d/p1/edit"}),
            json!({"id":"f1","name":"Specs","mimeType":FOLDER_MIME}),
            json!({"id":"t1","name":"notes.md","mimeType":"text/markdown","size":"120","webViewLink":"https://evil.example/x"}),
            json!({"id":"s1","name":"Budget","mimeType":"application/vnd.google-apps.spreadsheet"}),
            json!({"id":"bad id","name":"x","mimeType":DOC_MIME}),
            json!({"name":"no id","mimeType":DOC_MIME}),
            json!({"id":"d2","name":"  ","mimeType":DOC_MIME}),
        ];
        let parsed = parse_items(&items);
        let ids: Vec<&str> = parsed.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["d1", "p1", "f1", "t1", "d2"]);
        assert_eq!(parsed[0].version, "42");
        assert_eq!(
            parsed[0].web_view_link.as_deref(),
            Some("https://docs.google.com/document/d/d1/edit")
        );
        assert_eq!(parsed[1].kind, ItemKind::Slides);
        assert_eq!(parsed[1].version, "7");
        assert_eq!(
            parsed[1].web_view_link.as_deref(),
            Some("https://docs.google.com/presentation/d/p1/edit")
        );
        assert_eq!(parsed[3].size, Some(120));
        assert_eq!(parsed[3].web_view_link, None); // not a Google host
        assert_eq!(parsed[4].name, "Untitled");
    }

    #[test]
    fn web_links_must_be_https_on_google() {
        assert!(safe_web_link("https://drive.google.com/file/d/x/view").is_some());
        for bad in [
            "http://docs.google.com/x",
            "https://google.com.evil.example/x",
            "https://evil.example/docs.google.com",
            "javascript:alert(1)",
        ] {
            assert_eq!(safe_web_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn pick_lists_keep_valid_named_entries() {
        let items = vec![
            json!({"id":"a1","name":"Eng"}),
            json!({"id":"b 2","name":"Bad id"}),
            json!({"id":"c3","name":" "}),
        ];
        assert_eq!(
            parse_pick_list(&items, pick_drive),
            vec![PickFolder {
                location: "drive/a1".into(),
                name: "Eng".into()
            }]
        );
    }

    #[test]
    fn root_metadata_must_be_a_live_folder() {
        let root = Root::Folder("F1".into());
        let ok = json!({"id":"F1","name":" Docs ","mimeType":FOLDER_MIME,"trashed":false});
        assert_eq!(parse_root_name(&root, &ok).unwrap(), "Docs");
        let file = json!({"id":"F1","name":"x","mimeType":DOC_MIME});
        assert_eq!(parse_root_name(&root, &file), Err(GoogleError::NotFound));
        let bin = json!({"id":"F1","name":"x","mimeType":FOLDER_MIME,"trashed":true});
        assert_eq!(parse_root_name(&root, &bin), Err(GoogleError::NotFound));
        assert_eq!(
            parse_root_name(&root, &json!({"id":"other"})),
            Err(GoogleError::Malformed)
        );
        let drive = Root::Drive("D1".into());
        assert_eq!(
            parse_root_name(&drive, &json!({"id":"D1","name":"Team"})).unwrap(),
            "Team"
        );
    }

    fn page(files: Vec<Value>) -> Value {
        json!({ "files": files })
    }

    fn doc(id: &str) -> Value {
        json!({"id":id,"name":id,"mimeType":DOC_MIME,"modifiedTime":"t"})
    }

    fn folder(id: &str) -> Value {
        json!({"id":id,"name":id,"mimeType":FOLDER_MIME})
    }

    async fn walk_pages(pages: HashMap<&'static str, Value>) -> Tree {
        walk("root", |parent, _| {
            let v = pages
                .get(parent.as_str())
                .cloned()
                .unwrap_or_else(|| page(vec![]));
            async move { Ok(v) }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn walks_nested_folders_into_id_chain_paths_and_prunes_empty_ones() {
        let tree = walk_pages(HashMap::from([
            ("root", page(vec![folder("A"), folder("Empty"), doc("d1")])),
            ("A", page(vec![doc("d2"), folder("B")])),
            ("B", page(vec![doc("d3")])),
        ]))
        .await;
        let rows: Vec<(&str, &str)> = tree
            .nodes
            .iter()
            .map(|n| (n.path.as_str(), n.parent_path.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("A", ""),
                ("d1", ""),
                ("A/d2", "A"),
                ("A/B", "A"),
                ("A/B/d3", "A/B")
            ]
        );
        assert!(!tree.truncated);
    }

    #[tokio::test]
    async fn the_walk_is_bounded_by_depth_and_document_count() {
        // A chain deeper than MAX_DEPTH: everything past the cap is cut.
        let mut chain: HashMap<String, Value> = HashMap::new();
        chain.insert("root".into(), page(vec![folder("L0"), doc("top")]));
        for i in 0..20 {
            chain.insert(
                format!("L{i}"),
                page(vec![folder(&format!("L{}", i + 1)), doc(&format!("x{i}"))]),
            );
        }
        let tree = walk("root", |parent, _| {
            let v = chain.get(&parent).cloned().unwrap_or_else(|| page(vec![]));
            async move { Ok(v) }
        })
        .await
        .unwrap();
        assert!(tree.truncated);
        let deepest = tree
            .nodes
            .iter()
            .map(|n| n.path.matches('/').count())
            .max()
            .unwrap();
        assert!(deepest <= MAX_DEPTH + 1, "deepest {deepest}");

        // More documents than MAX_FILES in one folder.
        let many: Vec<Value> = (0..MAX_FILES + 25).map(|i| doc(&format!("d{i}"))).collect();
        let tree = walk_pages(HashMap::from([("root", page(many))])).await;
        assert_eq!(tree.nodes.len(), MAX_FILES);
        assert!(tree.truncated);
    }

    #[tokio::test]
    async fn a_folder_seen_twice_is_listed_once() {
        let tree = walk_pages(HashMap::from([
            ("root", page(vec![folder("A"), folder("B")])),
            ("A", page(vec![folder("B"), doc("d1")])),
            ("B", page(vec![doc("d2")])),
        ]))
        .await;
        assert_eq!(tree.nodes.iter().filter(|n| n.item.id == "B").count(), 1);
    }

    #[test]
    fn export_cleanup_drops_image_blobs_and_caps_the_size() {
        let raw = "# Title\n\nText ![][image1]\n\n[image1]: <data:image/png;base64,AAAA>\n";
        assert_eq!(finish_text(raw, false), "# Title\n\nText ![][image1]\n\n");
        let long = "a".repeat(MAX_TEXT_BYTES + 10);
        let out = finish_text(&long, false);
        assert!(out.len() < MAX_TEXT_BYTES + 200 && out.contains("longer than Astryn keeps"));
        assert!(finish_text("short", true).contains("longer than Astryn keeps"));
    }
}
