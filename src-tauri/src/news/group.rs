//! Deterministic average-linkage story grouping over embeddings + IDF word overlap.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

pub const JOIN_AT: f32 = 0.88;
pub const WORD_WEIGHT: f32 = 0.3;
pub const WINDOW_HOURS: i64 = 72;
/// Newest articles compared at once. Every pair takes 4 bytes, so 4,000 is 64 MB.
pub const MAX_DOCS: usize = 4_000;

pub struct Doc<'a> {
    pub text: &'a str,
    pub vector: &'a [f32],
    pub story: Option<i64>,
}

fn words(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter_map(|raw| {
            let lower = raw.to_lowercase();
            let len = lower.chars().count();
            if len <= 2 {
                return None;
            }
            if len > 4 && lower.ends_with('s') {
                Some(lower[..lower.len() - 1].to_string())
            } else {
                Some(lower)
            }
        })
        .collect()
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn overlap(a: &[(u32, f32)], b: &[(u32, f32)], denom: f32) -> f32 {
    let mut shared = 0.0f32;
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < a.len() && ib < b.len() {
        match a[ia].0.cmp(&b[ib].0) {
            Ordering::Less => ia += 1,
            Ordering::Greater => ib += 1,
            Ordering::Equal => {
                shared += a[ia].1;
                ia += 1;
                ib += 1;
            }
        }
    }
    shared / denom.max(1.0)
}

fn pair_score(
    i: usize,
    j: usize,
    docs: &[Doc<'_>],
    lower: &[String],
    weighted: &[Vec<(u32, f32)>],
    total_idf: &[f32],
) -> f32 {
    if docs[i].vector.is_empty() || docs[j].vector.is_empty() {
        return if !lower[i].is_empty() && lower[i] == lower[j] {
            1.0
        } else {
            0.0
        };
    }
    let denom = total_idf[i].min(total_idf[j]);
    dot(docs[i].vector, docs[j].vector) + WORD_WEIGHT * overlap(&weighted[i], &weighted[j], denom)
}

pub fn group(docs: &[Doc<'_>]) -> Vec<Vec<usize>> {
    let n = docs.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![vec![0]];
    }

    let lower: Vec<String> = docs.iter().map(|d| d.text.to_lowercase()).collect();
    let doc_words: Vec<HashSet<String>> = docs.iter().map(|d| words(d.text)).collect();

    // Assign compact integer ids and document frequencies in deterministic order.
    let mut vocab: HashMap<String, (u32, usize)> = HashMap::new();
    let mut doc_ids: Vec<Vec<u32>> = Vec::with_capacity(n);
    for set in &doc_words {
        let mut ids = Vec::with_capacity(set.len());
        for w in set {
            let next_id = vocab.len() as u32;
            let entry = vocab.entry(w.clone()).or_insert((next_id, 0));
            entry.1 += 1;
            ids.push(entry.0);
        }
        ids.sort_unstable();
        doc_ids.push(ids);
    }

    let n_f32 = n as f32;
    let mut idf_by_id = vec![0.0f32; vocab.len()];
    for &(id, df) in vocab.values() {
        idf_by_id[id as usize] = (n_f32 / df as f32).ln();
    }

    let mut weighted: Vec<Vec<(u32, f32)>> = Vec::with_capacity(n);
    let mut total_idf: Vec<f32> = Vec::with_capacity(n);
    for ids in doc_ids {
        let pairs: Vec<(u32, f32)> = ids
            .into_iter()
            .map(|id| (id, idf_by_id[id as usize]))
            .collect();
        let sum: f32 = pairs.iter().map(|(_, w)| *w).sum();
        total_idf.push(sum);
        weighted.push(pairs);
    }

    // Compute upper triangle of scores in parallel into a flat matrix.
    let mut scores = vec![0.0f32; n * n];
    scores.par_chunks_mut(n).enumerate().for_each(|(i, row)| {
        for j in (i + 1)..n {
            row[j] = pair_score(i, j, docs, &lower, &weighted, &total_idf);
        }
    });

    let get_score = |i: usize, j: usize| -> f32 {
        if i < j {
            scores[i * n + j]
        } else {
            scores[j * n + i]
        }
    };

    // Start with one cluster per doc, keeping docs sharing the same `story` together.
    let mut members: Vec<Vec<usize>> = Vec::with_capacity(n);
    let mut cluster_of = vec![0usize; n];
    let mut story_cluster: HashMap<i64, usize> = HashMap::new();
    for (i, d) in docs.iter().enumerate() {
        if let Some(sid) = d.story {
            if let Some(&cid) = story_cluster.get(&sid) {
                cluster_of[i] = cid;
                members[cid].push(i);
                continue;
            }
            let cid = members.len();
            story_cluster.insert(sid, cid);
            cluster_of[i] = cid;
            members.push(vec![i]);
        } else {
            let cid = members.len();
            cluster_of[i] = cid;
            members.push(vec![i]);
        }
    }

    // Candidate pairs across distinct starting clusters, best first (deterministic).
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            if cluster_of[i] != cluster_of[j] {
                let s = scores[i * n + j];
                if s >= JOIN_AT {
                    pairs.push((s, i, j));
                }
            }
        }
    }
    pairs.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    for (_score, i, j) in pairs {
        let ci = cluster_of[i];
        let cj = cluster_of[j];
        if ci == cj {
            continue;
        }
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for &a in &members[ci] {
            for &b in &members[cj] {
                sum += get_score(a, b) as f64;
                count += 1;
            }
        }
        if count > 0 && (sum / count as f64) >= JOIN_AT as f64 {
            let (keep, drop_c) = if ci < cj { (ci, cj) } else { (cj, ci) };
            let moved = std::mem::take(&mut members[drop_c]);
            for &idx in &moved {
                cluster_of[idx] = keep;
            }
            members[keep].extend(moved);
        }
    }

    let mut out: Vec<Vec<usize>> = members
        .into_iter()
        .filter(|m| !m.is_empty())
        .map(|mut m| {
            m.sort_unstable();
            m
        })
        .collect();
    out.sort_by_key(|m| m[0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc<'a>(text: &'a str, vector: &'a [f32], story: Option<i64>) -> Doc<'a> {
        Doc {
            text,
            vector,
            story,
        }
    }

    #[test]
    fn joins_similar_and_keeps_different_apart() {
        let v1 = [1.0f32, 0.0];
        let v2 = [0.95f32, 0.0];
        let v3 = [0.0f32, 1.0];
        let docs = [
            doc("alpha beta", &v1, None),
            doc("alpha gamma", &v2, None),
            doc("delta epsilon", &v3, None),
        ];
        assert_eq!(group(&docs), vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn average_linkage_prevents_chaining() {
        // A ~ B (dot 0.92), B ~ C (dot 0.90), A !~ C (dot 0.50).
        // After {A, B} join first, avg({A,B}, {C}) = (0.50 + 0.90) / 2 = 0.70 < 0.88.
        let a = [1.0f32, 0.0, 0.0];
        let b = [0.92f32, 0.3919, 0.0];
        // Pick C so dot(B,C) ~= 0.90 and dot(A,C) = 0.50:
        // 0.92*0.50 + 0.3919*y = 0.90 => y ~= (0.90 - 0.46) / 0.3919 = 1.123
        let c = [0.50f32, 1.123, 0.0];
        let docs = [
            doc("one", &a, None),
            doc("two", &b, None),
            doc("three", &c, None),
        ];
        assert_eq!(group(&docs), vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn existing_stories_stay_together() {
        let a = [1.0f32, 0.0];
        let b = [0.0f32, 1.0];
        let c = [0.95f32, 0.0];
        let docs = [
            doc("first story part", &a, Some(10)),
            doc("second story part", &b, Some(10)),
            doc("third unrelated", &c, None),
        ];
        // Docs 0 and 1 start together even with orthogonal vectors; average with 2 is (0.95 + 0) / 2 < 0.88.
        assert_eq!(group(&docs), vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn empty_vectors_only_join_on_exact_lowercase_text() {
        let v = [1.0f32, 0.0];
        let docs = [
            doc("Same Headline", &[], None),
            doc("same headline", &[], None),
            doc("same headline today", &[], None),
            doc("Same Headline", &v, None),
        ];
        // All empty-vector pairs with exact lowercase text match; doc 3 also matches lower text.
        // Wait: doc 3 has a vector while 0/1 have empty vectors, so rule still checks exact lowercase text.
        assert_eq!(group(&docs), vec![vec![0, 1, 3], vec![2]]);
    }

    #[test]
    fn output_is_deterministic() {
        let v1 = [0.9f32, 0.1];
        let v2 = [0.9f32, 0.1];
        let v3 = [0.1f32, 0.9];
        let docs = [
            doc("floods hit dhaka", &v1, None),
            doc("flood hit dhaka", &v2, None),
            doc("markets rally today", &v3, None),
        ];
        let first = group(&docs);
        for _ in 0..5 {
            assert_eq!(group(&docs), first);
        }
    }

    #[test]
    fn plural_trimming_rule() {
        let set = words("hi cats talks floods classes as has");
        assert!(!set.contains("hi"));
        assert!(!set.contains("as"));
        assert!(set.contains("cats")); // removing 's' leaves 3 chars, not > 3
        assert!(set.contains("has"));
        assert!(set.contains("talk")); // 4 chars remain
        assert!(set.contains("flood")); // 5 chars remain
        assert!(set.contains("classe")); // one trailing 's' removed
    }
}
