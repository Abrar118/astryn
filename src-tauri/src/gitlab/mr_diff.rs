//! Per-file changes of a merge request, from the `/diffs` endpoint (one entry
//! per file, each carrying a hunks-only unified patch).

use serde_json::Value;

use super::{page_items, project_api_path, str_at, valid_iid, GitlabError, PAGE_LEN};
use crate::code_host::{PrDiff, PrDiffFile, RepositoryName};

/// Same ceiling as the GitHub diff view: this many pages of `PAGE_LEN` files.
pub const DIFF_MAX_FILES: usize = 3000;
pub const DIFF_MAX_PAGES: usize = DIFF_MAX_FILES / PAGE_LEN;

pub fn diffs_path(repo: &RepositoryName, iid: i64, page: usize) -> Result<String, GitlabError> {
    if !valid_iid(iid) {
        return Err(GitlabError::Malformed);
    }
    Ok(format!(
        "{}/merge_requests/{iid}/diffs?per_page={PAGE_LEN}&page={page}",
        project_api_path(repo)
    ))
}

/// `+` / `-` lines of a hunks-only patch (there are no `---`/`+++` headers).
fn count_lines(patch: &str) -> (i64, i64) {
    patch.lines().fold((0, 0), |(add, del), line| {
        if line.starts_with('+') {
            (add + 1, del)
        } else if line.starts_with('-') {
            (add, del + 1)
        } else {
            (add, del)
        }
    })
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool) == Some(true)
}

/// One `/diffs` page → files. `web_url` is the MR's page; each file links to
/// its diff view.
pub fn parse_diff_page(page: &Value, web_url: &str) -> Result<Vec<PrDiffFile>, GitlabError> {
    page_items(page)?
        .iter()
        .map(|f| {
            let new_path = str_at(f, "new_path").ok_or(GitlabError::Malformed)?;
            let old_path = str_at(f, "old_path");
            let change_type = if flag(f, "new_file") {
                "added"
            } else if flag(f, "deleted_file") {
                "removed"
            } else if flag(f, "renamed_file") {
                "renamed"
            } else {
                "modified"
            };
            let patch = str_at(f, "diff").filter(|d| !d.is_empty());
            let (additions, deletions) = patch.as_deref().map(count_lines).unwrap_or((0, 0));
            Ok(PrDiffFile {
                previous_path: (change_type == "renamed")
                    .then_some(old_path)
                    .flatten()
                    .filter(|old| old != &new_path),
                path: new_path,
                change_type: change_type.into(),
                additions,
                deletions,
                changes: additions + deletions,
                patch,
                blob_url: Some(format!("{web_url}/diffs")),
            })
        })
        .collect()
}

/// Assemble the shared payload; `truncated` means the page bound cut the list.
pub fn build_diff(
    repo: &RepositoryName,
    iid: i64,
    files: Vec<PrDiffFile>,
    truncated: bool,
) -> PrDiff {
    PrDiff {
        repo: repo.canonical.clone(),
        number: iid,
        total_files: files.len(),
        truncated,
        files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_host::parse_project_path;
    use serde_json::json;

    fn page() -> Value {
        json!([
            { "old_path": "src/lib.rs", "new_path": "src/lib.rs",
              "new_file": false, "renamed_file": false, "deleted_file": false,
              "diff": "@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n+    more();\n }\n" },
            { "old_path": "docs/new.md", "new_path": "docs/new.md", "new_file": true,
              "renamed_file": false, "deleted_file": false, "diff": "@@ -0,0 +1 @@\n+# New\n" },
            { "old_path": "gone.txt", "new_path": "gone.txt", "new_file": false,
              "renamed_file": false, "deleted_file": true, "diff": "@@ -1 +0,0 @@\n-bye\n" },
            { "old_path": "old name.txt", "new_path": "new name.txt", "new_file": false,
              "renamed_file": true, "deleted_file": false, "diff": "" },
            { "old_path": "logo.png", "new_path": "logo.png", "new_file": false,
              "renamed_file": false, "deleted_file": false, "diff": "" }
        ])
    }

    #[test]
    fn splits_files_with_status_counts_and_patches() {
        let files = parse_diff_page(&page(), "https://gitlab.com/a/b/-/merge_requests/7").unwrap();
        assert_eq!(files.len(), 5);

        let f = &files[0];
        assert_eq!(f.path, "src/lib.rs");
        assert_eq!(f.change_type, "modified");
        assert_eq!((f.additions, f.deletions, f.changes), (2, 1, 3));
        assert!(f.patch.as_deref().unwrap().starts_with("@@ -1,3 +1,4 @@"));
        assert_eq!(
            f.blob_url.as_deref(),
            Some("https://gitlab.com/a/b/-/merge_requests/7/diffs")
        );

        assert_eq!(files[1].change_type, "added");
        assert_eq!(files[2].change_type, "removed");
        assert_eq!(files[2].deletions, 1);

        let renamed = &files[3];
        assert_eq!(renamed.path, "new name.txt");
        assert_eq!(renamed.previous_path.as_deref(), Some("old name.txt"));
        assert_eq!(renamed.change_type, "renamed");
        assert_eq!(renamed.patch, None);

        // Binary / collapsed files carry an empty diff and render as "no patch".
        assert_eq!(files[4].patch, None);
        assert_eq!(files[4].previous_path, None);
    }

    #[test]
    fn diff_payload_and_paths() {
        let repo = parse_project_path("acme/platform/api").unwrap();
        assert_eq!(
            diffs_path(&repo, 7, 2).unwrap(),
            "projects/acme%2Fplatform%2Fapi/merge_requests/7/diffs?per_page=100&page=2"
        );
        assert!(diffs_path(&repo, 0, 1).is_err());
        let diff = build_diff(&repo, 7, Vec::new(), false);
        assert_eq!(
            (diff.repo.as_str(), diff.number, diff.total_files),
            ("acme/platform/api", 7, 0)
        );
        assert!(parse_diff_page(&json!({ "message": "x" }), "u").is_err());
        assert!(parse_diff_page(&json!([{ "old_path": "a" }]), "u").is_err());
    }
}
