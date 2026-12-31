//! Disk-cached article images fetched through the link-preview SSRF guards.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use sqlx::SqlitePool;
use tokio::sync::Semaphore;

use super::outlets;
use crate::link_preview::fetch::{fetch_image_bytes, fetch_page_image_url};

const DIR_NAME: &str = "news-images";
const FAIL_TTL: Duration = Duration::from_secs(3600);
const STALE_TMP_AGE: Duration = Duration::from_secs(5 * 60);

static DOWNLOAD_LIMIT: Semaphore = Semaphore::const_new(4);
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn failures() -> &'static Mutex<HashMap<i64, Instant>> {
    static MAP: OnceLock<Mutex<HashMap<i64, Instant>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn recently_failed(article_id: i64, now: Instant) -> bool {
    let mut map = failures().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&article_id).copied() {
        Some(at) if now.saturating_duration_since(at) < FAIL_TTL => true,
        Some(_) => {
            map.remove(&article_id);
            false
        }
        None => false,
    }
}

fn remember_failure(article_id: i64, now: Instant) {
    let mut map = failures().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, at| now.saturating_duration_since(*at) < FAIL_TTL);
    map.insert(article_id, now);
}

pub fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR_NAME)
}

/// Detect a supported image format from its first bytes (never trusts headers or names).
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if matches!(brand, b"avif" | b"avis") {
            Some("image/avif")
        } else if matches!(brand, b"mif1" | b"msf1") {
            let box_len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
            let end = box_len.min(bytes.len()).min(64);
            bytes
                .get(16..end)
                .is_some_and(|rest| rest.chunks_exact(4).any(|c| matches!(c, b"avif" | b"avis")))
                .then_some("image/avif")
        } else {
            None
        }
    } else {
        None
    }
}

async fn read_cached(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = tokio::fs::read(path).await.ok()?;
    match sniff_mime(&bytes) {
        Some(mime) => Some((bytes, mime)),
        None => {
            let _ = tokio::fs::remove_file(path).await;
            None
        }
    }
}

async fn write_atomic(dir: &Path, path: &Path, article_id: i64, bytes: &[u8]) {
    if tokio::fs::create_dir_all(dir).await.is_err() {
        return;
    }
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("{article_id}.{}.{seq}.tmp", std::process::id()));
    if tokio::fs::write(&tmp, bytes).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
        return;
    }
    if tokio::fs::rename(&tmp, path).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
}

/// Load a cached article image, or download it once through `link_preview::fetch`.
/// Only ids present in `news_articles` are ever turned into cache paths.
pub async fn load(
    data_dir: &Path,
    pool: &SqlitePool,
    article_id: i64,
) -> Option<(Vec<u8>, &'static str)> {
    let row: Option<(String, String, Option<String>)> =
        sqlx::query_as("SELECT outlet, url, image_url FROM news_articles WHERE id = ?1")
            .bind(article_id)
            .fetch_optional(pool)
            .await
            .ok()?;
    let (outlet_id, page_url, image_url) = row?;

    let dir = cache_dir(data_dir);
    let path = dir.join(article_id.to_string());
    if let Some(hit) = read_cached(&path).await {
        return Some(hit);
    }
    if recently_failed(article_id, Instant::now()) {
        return None;
    }

    let _permit = DOWNLOAD_LIMIT.acquire().await.ok()?;
    if let Some(hit) = read_cached(&path).await {
        return Some(hit);
    }
    if recently_failed(article_id, Instant::now()) {
        return None;
    }

    let target_url = match image_url {
        Some(url) => Some(url),
        None if outlets::outlet(&outlet_id).is_some_and(|o| !o.via_google) => {
            fetch_page_image_url(&page_url).await.ok().flatten()
        }
        None => None,
    };
    let Some(target_url) = target_url else {
        remember_failure(article_id, Instant::now());
        return None;
    };

    let Ok((bytes, _header_mime)) = fetch_image_bytes(&target_url).await else {
        remember_failure(article_id, Instant::now());
        return None;
    };
    let Some(mime) = sniff_mime(&bytes) else {
        remember_failure(article_id, Instant::now());
        return None;
    };

    write_atomic(&dir, &path, article_id, &bytes).await;
    Some((bytes, mime))
}

/// Delete cached image files whose article no longer exists in SQLite.
pub async fn clean(data_dir: &Path, pool: &SqlitePool) {
    let dir = cache_dir(data_dir);
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    let Ok(ids) = sqlx::query_scalar::<_, i64>("SELECT id FROM news_articles")
        .fetch_all(pool)
        .await
    else {
        return;
    };
    let valid: HashSet<i64> = ids.into_iter().collect();
    let now = SystemTime::now();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(ft) = entry.file_type().await else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Ok(id) = name_str.parse::<i64>() {
            if !valid.contains(&id) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        } else if name_str.ends_with(".tmp") {
            let stale = entry
                .metadata()
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age >= STALE_TMP_AGE);
            if stale {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
}

/// Delete the entire cached-images folder and forget cached failures.
pub async fn wipe_dir(data_dir: &Path) {
    failures().lock().unwrap_or_else(|e| e.into_inner()).clear();
    let dir = cache_dir(data_dir);
    let _ = tokio::fs::remove_dir_all(&dir).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::news::outlets::Topic;
    use crate::news::store::{self, NewArticle};
    use time::macros::datetime;

    #[test]
    fn sniff_mime_checks_magic_bytes() {
        assert_eq!(sniff_mime(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_mime(b"GIF89a..."), Some("image/gif"));
        assert_eq!(sniff_mime(b"RIFF1234WEBP...."), Some("image/webp"));
        assert_eq!(sniff_mime(b"\0\0\0\x18ftypavif...."), Some("image/avif"));
        assert_eq!(
            sniff_mime(b"\0\0\0\x1cftypmif1\0\0\0\0avif"),
            Some("image/avif")
        );
        assert_eq!(sniff_mime(b"<svg></svg>"), None);
        assert_eq!(sniff_mime(b"not an image"), None);
    }

    #[tokio::test]
    async fn clean_removes_orphans_and_wipe_dir_removes_folder() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let now = datetime!(2027-01-01 00:00:00 UTC);
        store::insert_articles(
            &pool,
            &[NewArticle {
                outlet: "bbc".into(),
                topic: Topic::World,
                title: "Kept".into(),
                summary: String::new(),
                url: "https://bbc/1".into(),
                image_url: None,
                published_ms: store::ms(now),
            }],
            now,
        )
        .await
        .unwrap();
        let keep_id: i64 = sqlx::query_scalar("SELECT id FROM news_articles")
            .fetch_one(&pool)
            .await
            .unwrap();
        let img_dir = cache_dir(dir.path());
        std::fs::create_dir_all(&img_dir).unwrap();
        std::fs::write(img_dir.join(keep_id.to_string()), b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(img_dir.join("999999"), b"\x89PNG\r\n\x1a\n").unwrap();

        clean(dir.path(), &pool).await;
        assert!(img_dir.join(keep_id.to_string()).is_file());
        assert!(!img_dir.join("999999").exists());

        // Cached valid file is returned by load().
        let loaded = load(dir.path(), &pool, keep_id).await.unwrap();
        assert_eq!(loaded.1, "image/png");

        // Unknown id returns None even if a file happens to exist.
        std::fs::write(img_dir.join("888888"), b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(load(dir.path(), &pool, 888_888).await.is_none());

        wipe_dir(dir.path()).await;
        assert!(!img_dir.exists());
    }
}
