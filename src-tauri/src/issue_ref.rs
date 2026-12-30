use regex::Regex;
use std::sync::OnceLock;

fn identifier_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b[A-Z][A-Z0-9]*-\d+\b").unwrap())
}

/// Extract a Linear issue identifier (e.g. "ENG-123") from a branch name or PR
/// title, normalized to uppercase. Branch wins over title. Shared by the GitHub
/// and Slack modules so neither depends on the other.
pub fn extract_linear_identifier(branch: &str, title: &str) -> Option<String> {
    for s in [branch, title] {
        if let Some(m) = identifier_regex().find(s) {
            return Some(m.as_str().to_uppercase());
        }
    }
    None
}

/// Every string shaped like an issue key in a branch name, then a title:
/// uppercased, deduplicated, in reading order. A key ends at anything that isn't
/// a letter or digit, so `PROJ-12_fix` counts. Callers must check the result
/// against tickets that exist: `release-2024` has the same shape.
pub fn issue_keys(branch: &str, title: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)[A-Z][A-Z0-9]*-[0-9]+").unwrap());
    let mut keys: Vec<String> = Vec::new();
    for s in [branch, title] {
        for m in re.find_iter(s) {
            let touches = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            if touches(s[..m.start()].chars().next_back()) || touches(s[m.end()..].chars().next()) {
                continue;
            }
            let key = m.as_str().to_uppercase();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_keys_finds_every_candidate_in_reading_order() {
        assert_eq!(
            issue_keys("feature-2/proj-12_login", "PROJ-12, OPS-7: fix login"),
            ["FEATURE-2", "PROJ-12", "OPS-7"]
        );
        assert_eq!(issue_keys("feature_PROJ-3", ""), ["PROJ-3"]);
        assert_eq!(issue_keys("PROJ-12a", "xPROJ- 9PROJ-1 plain"), [""; 0]);
    }

    #[test]
    fn extracts_uppercase_from_branch() {
        assert_eq!(
            extract_linear_identifier("feature/ENG-123-fix", ""),
            Some("ENG-123".to_string())
        );
    }

    #[test]
    fn normalizes_lowercase_branch() {
        assert_eq!(
            extract_linear_identifier("eng-123-fix", ""),
            Some("ENG-123".to_string())
        );
    }

    #[test]
    fn falls_back_to_title() {
        assert_eq!(
            extract_linear_identifier("main", "Fix ENG-7: crash"),
            Some("ENG-7".to_string())
        );
    }

    #[test]
    fn rejects_embedded_substring() {
        // No word boundary around the candidate -> not a real identifier.
        assert_eq!(extract_linear_identifier("xENG-123y", ""), None);
    }

    #[test]
    fn release_like_extracts_but_is_filtered_at_join() {
        // `release-2024` validly matches the pattern; it only becomes a chip if it
        // joins a real cached issue (verified in the DB-join task), so extraction
        // must surface it here.
        assert_eq!(
            extract_linear_identifier("release-2024", ""),
            Some("RELEASE-2024".to_string())
        );
    }

    #[test]
    fn returns_none_when_absent() {
        assert_eq!(extract_linear_identifier("main", "just a title"), None);
    }
}
