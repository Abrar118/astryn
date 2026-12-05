//! Repository catalog for the favorite-repository picker.

use serde_json::Value;

use super::{page_items, str_at, GitlabError, PAGE_LEN};
use crate::code_host::parse_project_path;

/// Total page budget (100 projects per page).
pub const CATALOG_MAX_PAGES: usize = 20;

/// Projects the viewer is a member of, names only.
pub fn catalog_path(page: usize) -> String {
    format!(
        "projects?membership=true&simple=true&archived=false&order_by=path&sort=asc&per_page={PAGE_LEN}&page={page}"
    )
}

/// `path_with_namespace` of one page, each validated. Projects whose path
/// can't be used safely in an API path are skipped, not failed: a catalog is a
/// convenience list and one odd project must not hide the rest.
pub fn parse_catalog_page(page: &Value) -> Result<Vec<String>, GitlabError> {
    page_items(page)?
        .iter()
        .map(|p| str_at(p, "path_with_namespace").ok_or(GitlabError::Malformed))
        .filter_map(|name| match name {
            Ok(name) => parse_project_path(&name).map(|r| Ok(r.canonical)),
            Err(e) => Some(Err(e)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_path_is_member_scoped() {
        assert_eq!(
            catalog_path(3),
            "projects?membership=true&simple=true&archived=false&order_by=path&sort=asc&per_page=100&page=3"
        );
    }

    #[test]
    fn catalog_page_parses_paths_and_skips_unusable_ones() {
        let page = json!([
            { "path_with_namespace": "acme/api" },
            { "path_with_namespace": "acme/platform/web.app" },
            { "path_with_namespace": "weird/na me" }
        ]);
        assert_eq!(
            parse_catalog_page(&page).unwrap(),
            vec!["acme/api", "acme/platform/web.app"]
        );
        assert!(parse_catalog_page(&json!([{ "id": 1 }])).is_err());
        assert!(parse_catalog_page(&json!({})).is_err());
    }
}
