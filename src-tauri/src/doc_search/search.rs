//! Keyword search over the chunk index (SQLite FTS5, BM25-ranked).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;
use sqlx::SqlitePool;

use super::embedder::embed_query;
use super::engine::Engine;

const CHUNK_POOL: i64 = 50; // chunks fetched, then grouped into files
pub const DEFAULT_LIMIT: usize = 20;
const RRF_K: f64 = 60.0;
const MAX_NAME_HITS: usize = 8;
/// Minimum cosine similarity for a semantic hit. Measured with BGE-base-en-v1.5:
/// good matches score 0.60 and above, unrelated sections below 0.50.
pub const MIN_SIMILARITY: f32 = 0.55;

const STOP_WORDS: &[&str] = &[
    "a", "an", "the", "of", "in", "on", "at", "to", "for", "and", "or", "is", "are", "was", "were",
    "be", "by", "with", "from", "what", "how", "who", "when", "where", "why", "which", "do",
    "does", "did", "my", "our", "your", "it", "this", "that", "i", "me",
];

#[derive(Debug, Serialize, PartialEq, Eq, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DocHit {
    pub source_id: String,
    pub path: String,
    pub title: String,
    /// Best-matching section of the file.
    pub heading_path: String,
    pub start_line: i64,
    pub snippet: String,
    /// How many other sections of the same file matched.
    pub more: usize,
    /// True when this hit matched by file name or path.
    pub name_match: bool,
}

fn query_words(input: &str) -> Vec<&str> {
    let raw: Vec<&str> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let kept: Vec<&str> = raw
        .iter()
        .copied()
        .filter(|w| !STOP_WORDS.contains(&w.to_ascii_lowercase().as_str()))
        .collect();
    if kept.is_empty() {
        raw
    } else {
        kept
    }
}

fn format_fts(words: &[&str], op: &str) -> Option<String> {
    let last = words.len().checked_sub(1)?;
    Some(
        words
            .iter()
            .enumerate()
            .map(|(i, w)| format!("\"{w}\"{}", if i == last { "*" } else { "" }))
            .collect::<Vec<_>>()
            .join(op),
    )
}

/// Turn what the user typed into a safe FTS5 query: each word quoted (so
/// operators and punctuation like `c++` or `"` can't cause a syntax error),
/// joined with OR so a long question still finds partial matches (BM25 ranks
/// the best first), and the last word treated as a prefix for type-ahead.
/// Common stop words are omitted when at least one other word remains.
/// `None` when nothing searchable was typed.
pub fn fts_query(input: &str) -> Option<String> {
    let words = query_words(input);
    format_fts(&words, " OR ")
}

/// One matching section, before sections are grouped into files.
#[derive(Debug, Clone)]
pub struct ChunkHit {
    pub id: i64,
    pub hit: DocHit,
}

type ChunkRow = (i64, String, String, String, String, i64, String);

fn chunk_hit(r: ChunkRow) -> ChunkHit {
    let (id, source_id, path, title, heading_path, start_line, snippet) = r;
    ChunkHit {
        id,
        hit: DocHit {
            source_id,
            path,
            title,
            heading_path,
            start_line,
            snippet,
            more: 0,
            name_match: false,
        },
    }
}

async fn run_fts(
    pool: &SqlitePool,
    fts: &str,
    source_id: Option<&str>,
    allowed_json: Option<&str>,
    limit: i64,
) -> Result<Vec<ChunkHit>, sqlx::Error> {
    let rows: Vec<ChunkRow> = sqlx::query_as(
        "SELECT c.id, c.source_id, c.path, c.title, c.heading_path, c.start_line,
                snippet(doc_chunks_fts, -1, '', '', '…', 24)
         FROM doc_chunks_fts
         JOIN doc_chunks c ON c.id = doc_chunks_fts.rowid
         WHERE doc_chunks_fts MATCH ?1 AND (?2 IS NULL OR c.source_id = ?2)
           AND (?4 IS NULL OR c.source_id IN (SELECT value FROM json_each(?4)))
         ORDER BY bm25(doc_chunks_fts, 3.0, 2.0, 1.0)
         LIMIT ?3",
    )
    .bind(fts)
    .bind(source_id)
    .bind(limit)
    .bind(allowed_json)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(chunk_hit).collect())
}

/// Best-first sections matching the words typed (BM25). For queries with 2 or
/// more remaining words after removing stop words, sections containing ALL
/// words come before partial (OR) matches without duplicates.
async fn keyword_chunks(
    pool: &SqlitePool,
    query: &str,
    source_id: Option<&str>,
    allowed: Option<&[String]>,
) -> Result<Vec<ChunkHit>, sqlx::Error> {
    let words = query_words(query);
    if words.is_empty() {
        return Ok(vec![]);
    }
    let allowed_json = allowed.map(|a| serde_json::to_string(a).unwrap_or_default());
    if words.len() >= 2 {
        let Some(and_q) = format_fts(&words, " AND ") else {
            return Ok(vec![]);
        };
        let mut hits =
            run_fts(pool, &and_q, source_id, allowed_json.as_deref(), CHUNK_POOL).await?;
        if hits.len() < CHUNK_POOL as usize {
            if let Some(or_q) = format_fts(&words, " OR ") {
                let mut seen: HashSet<i64> = hits.iter().map(|h| h.id).collect();
                let partial =
                    run_fts(pool, &or_q, source_id, allowed_json.as_deref(), CHUNK_POOL).await?;
                for h in partial {
                    if seen.insert(h.id) {
                        hits.push(h);
                        if hits.len() >= CHUNK_POOL as usize {
                            break;
                        }
                    }
                }
            }
        }
        return Ok(hits);
    }
    let Some(or_q) = format_fts(&words, " OR ") else {
        return Ok(vec![]);
    };
    run_fts(pool, &or_q, source_id, allowed_json.as_deref(), CHUNK_POOL).await
}

fn normalize_name(s: &str) -> String {
    s.replace(['_', '-', '.', '/'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn title_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, _)) if crate::local_docs::format_of(name).is_some() => stem.to_string(),
        _ => name.to_string(),
    }
}

/// 0 = exact stem, 1 = stem starts with query, 2 = all words in name, 3 = all words in path.
fn rank_file_match(
    path: &str,
    name: &str,
    stem: &str,
    norm_query: &str,
    words: &[String],
) -> Option<u8> {
    let norm_stem = normalize_name(stem);
    let norm_name = normalize_name(name);
    let norm_path = normalize_name(path);
    if norm_stem == norm_query {
        Some(0)
    } else if norm_stem.starts_with(norm_query) {
        Some(1)
    } else if words.iter().all(|w| norm_name.contains(w.as_str())) {
        Some(2)
    } else if words.iter().all(|w| norm_path.contains(w.as_str())) {
        Some(3)
    } else {
        None
    }
}

/// Files whose path or title contains every query word, ranked best-first and
/// capped at `MAX_NAME_HITS`. Includes files without indexed text (such as PDFs)
/// from both `docs_files` and local folders.
async fn name_hits(
    pool: &SqlitePool,
    query: &str,
    source_id: Option<&str>,
    allowed: Option<&[String]>,
) -> Result<Vec<DocHit>, sqlx::Error> {
    let words: Vec<String> = query_words(query)
        .into_iter()
        .map(|w| w.to_lowercase())
        .collect();
    if words.is_empty() {
        return Ok(vec![]);
    }
    let norm_query = words.join(" ");
    let allowed_json = allowed.map(|a| serde_json::to_string(a).unwrap_or_default());

    let mut files: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT source_id, path, name, parent_path
         FROM docs_files
         WHERE kind = 'blob'
           AND (?1 IS NULL OR source_id = ?1)
           AND (?2 IS NULL OR source_id IN (SELECT value FROM json_each(?2)))",
    )
    .bind(source_id)
    .bind(allowed_json.as_deref())
    .fetch_all(pool)
    .await?;

    let local_sources: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, location FROM docs_sources
         WHERE kind = 'local' AND location IS NOT NULL
           AND (?1 IS NULL OR id = ?1)
           AND (?2 IS NULL OR id IN (SELECT value FROM json_each(?2)))",
    )
    .bind(source_id)
    .bind(allowed_json.as_deref())
    .fetch_all(pool)
    .await?;

    if !local_sources.is_empty() {
        let scanned = tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            for (sid, location) in local_sources {
                if let Ok(scan) = crate::local_docs::scan_folder(std::path::Path::new(&location)) {
                    for node in scan.nodes {
                        if node.kind == "blob" {
                            out.push((sid.clone(), node.path, node.name, node.parent_path));
                        }
                    }
                }
            }
            out
        })
        .await
        .unwrap_or_default();
        files.extend(scanned);
    }

    struct Ranked {
        rank: u8,
        hit: DocHit,
    }

    let mut seen = HashSet::new();
    let mut ranked: Vec<Ranked> = Vec::new();
    for (sid, path, name, parent_path) in files {
        if !seen.insert((sid.clone(), path.clone())) {
            continue;
        }
        let base = if name.is_empty() {
            path.rsplit('/').next().unwrap_or(&path)
        } else {
            name.as_str()
        };
        let stem = title_of(base);
        let Some(rank) = rank_file_match(&path, base, &stem, &norm_query, &words) else {
            continue;
        };
        let folder = if !parent_path.is_empty() {
            parent_path
        } else {
            path.rsplit_once('/')
                .map(|(d, _)| d)
                .unwrap_or("")
                .to_string()
        };
        ranked.push(Ranked {
            rank,
            hit: DocHit {
                source_id: sid,
                path,
                title: stem,
                heading_path: String::new(),
                start_line: 1,
                snippet: folder,
                more: 0,
                name_match: true,
            },
        });
    }

    ranked.sort_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| a.hit.title.len().cmp(&b.hit.title.len()))
            .then_with(|| a.hit.path.cmp(&b.hit.path))
            .then_with(|| a.hit.source_id.cmp(&b.hit.source_id))
    });
    ranked.truncate(MAX_NAME_HITS);

    let mut out = Vec::with_capacity(ranked.len());
    for mut item in ranked {
        let first: Option<(String, i64)> = sqlx::query_as(
            "SELECT heading_path, start_line FROM doc_chunks
             WHERE source_id = ?1 AND path = ?2
             ORDER BY start_line ASC, id ASC LIMIT 1",
        )
        .bind(&item.hit.source_id)
        .bind(&item.hit.path)
        .fetch_optional(pool)
        .await?;
        if let Some((heading, line)) = first {
            item.hit.heading_path = heading;
            item.hit.start_line = line;
        }
        out.push(item.hit);
    }
    Ok(out)
}

/// Best-first sections closest in meaning to the query. `None` when semantic
/// search can't run (model missing or failing, or nothing embedded yet).
async fn semantic_chunks(
    pool: &SqlitePool,
    engine: &Arc<Engine>,
    query: &str,
    source_id: Option<&str>,
    allowed: Option<&[String]>,
) -> Option<Vec<ChunkHit>> {
    // Cheapest checks first: nothing embedded yet, or no usable model, and the
    // vectors are never read into memory.
    if !engine.has_vectors(pool).await {
        return None;
    }
    let embedder = engine.embedder().await.ok()?;
    let vectors = engine.vectors(pool).await.ok()?;
    let q = query.to_string();
    let qv = tokio::task::spawn_blocking(move || embed_query(embedder.as_ref(), &q))
        .await
        .ok()?
        .ok()?;
    // Vectors are unit length, so the dot product is the cosine similarity.
    let mut scored: Vec<(f32, i64)> = vectors
        .iter()
        .filter(|v| source_id.is_none_or(|s| s == v.source_id))
        .filter(|v| allowed.is_none_or(|a| a.contains(&v.source_id)))
        .map(|v| {
            (
                v.vector.iter().zip(&qv).map(|(a, b)| a * b).sum::<f32>(),
                v.id,
            )
        })
        .filter(|(score, _)| *score >= MIN_SIMILARITY)
        .collect();
    if scored.is_empty() {
        return Some(vec![]);
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(CHUNK_POOL as usize);
    let ids: Vec<i64> = scored.iter().map(|s| s.1).collect();
    let rows: Vec<ChunkRow> = sqlx::query_as(
        "SELECT id, source_id, path, title, heading_path, start_line, substr(content, 1, 200)
         FROM doc_chunks WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(serde_json::to_string(&ids).ok()?)
    .fetch_all(pool)
    .await
    .ok()?;
    let mut by_id: HashMap<i64, ChunkHit> = rows.into_iter().map(|r| (r.0, chunk_hit(r))).collect();
    // A chunk deleted since the cache was read is simply absent.
    Some(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

/// Reciprocal Rank Fusion of two best-first lists of ids (meaning weighs a
/// little more than keywords). An id in both lists beats one in either alone.
fn rrf(keyword: &[i64], semantic: &[i64]) -> Vec<i64> {
    let mut score: HashMap<i64, f64> = HashMap::new();
    for (list, weight) in [(keyword, 1.0), (semantic, 1.2)] {
        for (rank, id) in list.iter().enumerate() {
            *score.entry(*id).or_default() += weight / (RRF_K + rank as f64 + 1.0);
        }
    }
    let mut ids: Vec<i64> = keyword.iter().chain(semantic).copied().collect();
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));
    ids.sort_by(|a, b| score[b].total_cmp(&score[a]));
    ids
}

/// Sections arrive best-first; the first section of each file is its best.
fn group_by_file(chunks: Vec<ChunkHit>, limit: usize) -> Vec<DocHit> {
    let mut hits: Vec<DocHit> = vec![];
    for c in chunks {
        let h = c.hit;
        match hits
            .iter_mut()
            .find(|x| x.source_id == h.source_id && x.path == h.path)
        {
            Some(x) => x.more += 1,
            None => hits.push(h),
        }
    }
    hits.truncate(limit);
    hits
}

#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    Keyword,
    Hybrid,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub mode: SearchMode,
    pub hits: Vec<DocHit>,
}

/// File name matches come first (at most 8), then keyword results merged with
/// meaning-based ones when `engine` is given and able to run, without repeating
/// a file. Keyword hits are always kept, so a model miss can't hide an exact
/// match. `allowed` limits the sources searched (`None`: all), so sources that
/// must not show up never take a result slot.
pub async fn search_hybrid(
    pool: &SqlitePool,
    engine: Option<&Arc<Engine>>,
    query: &str,
    source_id: Option<&str>,
    allowed: Option<&[String]>,
    limit: usize,
) -> Result<SearchResult, sqlx::Error> {
    let names = name_hits(pool, query, source_id, allowed).await?;
    let keyword = keyword_chunks(pool, query, source_id, allowed).await?;
    let semantic = match engine {
        Some(e) if !query.trim().is_empty() => {
            semantic_chunks(pool, e, query, source_id, allowed).await
        }
        _ => None,
    };
    let (mode, text_hits) = match semantic {
        None => (SearchMode::Keyword, group_by_file(keyword, limit)),
        Some(semantic) => {
            let order = rrf(
                &keyword.iter().map(|c| c.id).collect::<Vec<_>>(),
                &semantic.iter().map(|c| c.id).collect::<Vec<_>>(),
            );
            // Keyword snippets (with the matched words) win over a plain text start.
            let mut by_id: HashMap<i64, ChunkHit> =
                semantic.into_iter().map(|c| (c.id, c)).collect();
            by_id.extend(keyword.into_iter().map(|c| (c.id, c)));
            let merged = order.iter().filter_map(|id| by_id.remove(id)).collect();
            (SearchMode::Hybrid, group_by_file(merged, limit))
        }
    };
    let mut seen_files: HashSet<(String, String)> = names
        .iter()
        .map(|h| (h.source_id.clone(), h.path.clone()))
        .collect();
    let mut hits = names;
    for h in text_hits {
        if hits.len() >= limit {
            break;
        }
        if seen_files.insert((h.source_id.clone(), h.path.clone())) {
            hits.push(h);
        }
    }
    hits.truncate(limit);
    Ok(SearchResult { mode, hits })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_search::index::{index_files, SourceFile};
    use std::time::Duration;

    async fn search_keyword(
        pool: &SqlitePool,
        query: &str,
        source_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DocHit>, sqlx::Error> {
        Ok(search_hybrid(pool, None, query, source_id, None, limit)
            .await?
            .hits)
    }

    #[test]
    fn query_is_quoted_or_joined_with_prefix_on_last_word() {
        assert_eq!(
            fts_query("vacation pol").unwrap(),
            "\"vacation\" OR \"pol\"*"
        );
        assert_eq!(
            fts_query("c++ \"1-1s\" AND NOT").unwrap(),
            "\"c\" OR \"1\" OR \"1s\" OR \"NOT\"*"
        );
        assert_eq!(fts_query("  ?!  "), None);
    }

    #[test]
    fn stop_words_are_ignored_unless_they_are_the_whole_query() {
        assert_eq!(
            fts_query("what is the leave policy").unwrap(),
            "\"leave\" OR \"policy\"*"
        );
        assert_eq!(
            fts_query("the and of").unwrap(),
            "\"the\" OR \"and\" OR \"of\"*"
        );
    }

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        for id in ["s", "t"] {
            sqlx::query(
                "INSERT INTO docs_sources (id, kind, name, location, position, created_at)
                 VALUES (?1, 'local', ?1, '/x', 0, 'now')",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        (dir, pool)
    }

    fn file(path: &str, text: &str) -> SourceFile {
        SourceFile {
            path: path.into(),
            title: path.into(),
            text: text.into(),
            markdown: true,
        }
    }

    #[tokio::test]
    async fn finds_ranks_groups_and_filters_by_source() {
        let (_d, pool) = pool().await;
        let long = format!(
            "# Leave\n{}\n\n# Travel\nvacation days abroad",
            "filler ".repeat(300)
        );
        index_files(
            &pool,
            "s",
            &[file("hr.md", &long), file("other.md", "# X\nunrelated")],
        )
        .await
        .unwrap();
        index_files(&pool, "t", &[file("t.md", "# T\nvacation policy")])
            .await
            .unwrap();

        let all = search_keyword(&pool, "vacation", None, 10).await.unwrap();
        assert_eq!(all.len(), 2);
        let hr = all.iter().find(|h| h.path == "hr.md").unwrap();
        assert_eq!(hr.heading_path, "Travel");

        let only_s = search_keyword(&pool, "vacation", Some("s"), 10)
            .await
            .unwrap();
        assert_eq!(only_s.len(), 1);
        assert!(
            search_keyword(&pool, "vacat", None, 10)
                .await
                .unwrap()
                .len()
                == 2
        ); // prefix
        assert!(search_keyword(&pool, "c++ \"", None, 10)
            .await
            .unwrap()
            .is_empty()); // no error
        assert_eq!(
            search_keyword(&pool, "vacation", None, 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn rrf_prefers_ids_found_by_both_and_weighs_meaning_higher() {
        // 2 is in both lists; 1 and 3 are each first in one list.
        assert_eq!(rrf(&[1, 2], &[3, 2]), vec![2, 3, 1]);
        assert_eq!(rrf(&[1], &[]), vec![1]);
    }

    #[tokio::test]
    async fn hybrid_finds_by_meaning_and_falls_back_to_keywords() {
        use crate::doc_search::engine::tests::{pool_with_chunks, topic_engine};
        let (_d, pool) = pool_with_chunks().await;
        let engine = topic_engine(Duration::from_secs(60));

        // Nothing embedded yet: keyword only, and "time away" matches no words.
        let r = search_hybrid(&pool, Some(&engine), "time away", None, None, 10)
            .await
            .unwrap();
        assert_eq!((r.mode, r.hits.len()), (SearchMode::Keyword, 0));

        engine.embed_pending(&pool, |_, _| {}).await.unwrap();
        let r = search_hybrid(&pool, Some(&engine), "time away", None, None, 10)
            .await
            .unwrap();
        assert_eq!(r.mode, SearchMode::Hybrid);
        assert_eq!(r.hits[0].path, "leave.md");

        // An exact keyword match is still found when meaning points elsewhere.
        let r = search_hybrid(&pool, Some(&engine), "pipeline", None, None, 10)
            .await
            .unwrap();
        assert!(r.hits.iter().any(|h| h.path == "deploy.md"));

        // Semantic search off (no engine): plain keyword results.
        let r = search_hybrid(&pool, None, "holiday", None, None, 10)
            .await
            .unwrap();
        assert_eq!(
            (r.mode, r.hits[0].path.as_str()),
            (SearchMode::Keyword, "leave.md")
        );
    }

    #[tokio::test]
    async fn all_words_match_ranks_before_partial_matches_without_duplicates() {
        let (_d, pool) = pool().await;
        index_files(
            &pool,
            "s",
            &[
                file("only-one.md", "# A\nalpha alpha alpha alpha"),
                file("both.md", "# B\nalpha and beta together"),
            ],
        )
        .await
        .unwrap();
        let hits = search_keyword(&pool, "what is alpha and beta", None, 10)
            .await
            .unwrap();
        assert_eq!(
            hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(),
            vec!["both.md", "only-one.md"]
        );
    }

    #[tokio::test]
    async fn unrelated_semantic_query_below_threshold_returns_empty_in_hybrid_mode() {
        use crate::doc_search::embedder::Embedder;
        use crate::doc_search::engine::tests::pool_with_chunks;
        use crate::doc_search::engine::{Device, LoadedModel};

        struct LowScoreEmbedder;
        impl Embedder for LowScoreEmbedder {
            fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
                Ok(texts
                    .iter()
                    .map(|t| {
                        if t.starts_with(crate::doc_search::embedder::QUERY_PREFIX) {
                            // Cosine with [1.0, 0.0] is 0.40 < MIN_SIMILARITY (0.55).
                            vec![0.4, (1.0f32 - 0.16).sqrt()]
                        } else {
                            vec![1.0, 0.0]
                        }
                    })
                    .collect())
            }
        }

        let (_d, pool) = pool_with_chunks().await;
        let engine = Engine::new(
            std::path::PathBuf::new(),
            Box::new(|_, _| {
                Ok(LoadedModel {
                    embedder: Arc::new(LowScoreEmbedder),
                    device: Device::Cpu,
                    gpu_error: None,
                })
            }),
            Duration::from_secs(60),
        );
        engine.embed_pending(&pool, |_, _| {}).await.unwrap();

        let r = search_hybrid(&pool, Some(&engine), "quantum toaster", None, None, 10)
            .await
            .unwrap();
        assert_eq!(r.mode, SearchMode::Hybrid);
        assert!(r.hits.is_empty());
    }

    #[tokio::test]
    async fn name_match_beats_text_match_orders_tiers_and_caps_at_eight() {
        let (_d, pool) = pool().await;
        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, owner, repo, branch, position, created_at)
             VALUES ('gh', 'github', 'G', 'o', 'r', 'main', 2, 'now')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let insert_doc = |pool: SqlitePool, path: String, name: String, parent: String| async move {
            sqlx::query(
                "INSERT INTO docs_files (source_id, path, name, kind, parent_path, sha, content, synced_at)
                 VALUES ('gh', ?1, ?2, 'blob', ?3, 's', '', 'now')",
            )
            .bind(path)
            .bind(name)
            .bind(parent)
            .execute(&pool)
            .await
            .unwrap();
        };

        insert_doc(
            pool.clone(),
            "docs/budget.md".into(),
            "budget.md".into(),
            "docs".into(),
        )
        .await;
        insert_doc(
            pool.clone(),
            "docs/budget-plan.md".into(),
            "budget-plan.md".into(),
            "docs".into(),
        )
        .await;
        insert_doc(
            pool.clone(),
            "docs/q4_budget.md".into(),
            "q4_budget.md".into(),
            "docs".into(),
        )
        .await;
        insert_doc(
            pool.clone(),
            "budget/notes.md".into(),
            "notes.md".into(),
            "budget".into(),
        )
        .await;
        insert_doc(
            pool.clone(),
            "docs/other.md".into(),
            "other.md".into(),
            "docs".into(),
        )
        .await;
        for i in 0..8 {
            insert_doc(
                pool.clone(),
                format!("extra/z-budget-{i}.md"),
                format!("z-budget-{i}.md"),
                "extra".into(),
            )
            .await;
        }
        // Index one section in docs/budget.md and one text-only file with many mentions.
        index_files(
            &pool,
            "gh",
            &[
                file("docs/budget.md", "# Overview\nbudget details"),
                file("docs/other.md", "# Other\nbudget budget budget budget"),
            ],
        )
        .await
        .unwrap();

        let hits = search_hybrid(&pool, None, "budget", Some("gh"), None, 20)
            .await
            .unwrap()
            .hits;
        let name_hits: Vec<&DocHit> = hits.iter().filter(|h| h.name_match).collect();
        assert_eq!(name_hits.len(), 8);
        assert_eq!(hits[0].path, "docs/budget.md");
        assert_eq!(hits[0].heading_path, "Overview");
        assert_eq!(hits[0].start_line, 1);
        assert_eq!(hits[0].snippet, "docs");
        assert_eq!(hits[1].path, "docs/budget-plan.md");
        // No duplicate of docs/budget.md from text results, and text-only file follows.
        assert_eq!(
            hits.iter().filter(|h| h.path == "docs/budget.md").count(),
            1
        );
        assert!(hits
            .iter()
            .any(|h| h.path == "docs/other.md" && !h.name_match));
    }

    #[tokio::test]
    async fn finds_local_pdf_by_name_and_respects_source_and_allowed_limits() {
        let (_d, pool) = pool().await;
        let folder = tempfile::tempdir().unwrap();
        let sub = folder.path().join("finance");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("annual-report.pdf"), b"%PDF-1.7").unwrap();
        let loc = folder.path().to_string_lossy().to_string();
        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, location, position, created_at)
             VALUES ('loc', 'local', 'Local', ?1, 3, 'now')",
        )
        .bind(&loc)
        .execute(&pool)
        .await
        .unwrap();

        let hits = search_hybrid(&pool, None, "annual report", None, None, 10)
            .await
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_id, "loc");
        assert_eq!(hits[0].path, "finance/annual-report.pdf");
        assert_eq!(hits[0].title, "annual-report");
        assert_eq!(hits[0].snippet, "finance");
        assert_eq!(hits[0].heading_path, "");
        assert_eq!(hits[0].start_line, 1);
        assert!(hits[0].name_match);

        // Excluded by `source_id`.
        assert!(
            search_hybrid(&pool, None, "annual report", Some("s"), None, 10)
                .await
                .unwrap()
                .hits
                .is_empty()
        );

        // Excluded by `allowed`.
        let allowed = vec!["s".to_string()];
        assert!(
            search_hybrid(&pool, None, "annual report", None, Some(&allowed), 10)
                .await
                .unwrap()
                .hits
                .is_empty()
        );
    }
}
