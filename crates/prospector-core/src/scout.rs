//! Zero-dependency pure-Rust BM25 + Date/Numeric Local & Research-Corpus Scout.
//!
//! Enforces Prospector's **Scout-First Rule** (`docs/PLAN.md` §2.3,
//! `docs/ELICITATION_DESIGN.md` §2.1): before asking a human a question or
//! solving a constraint problem, fast local full-text BM25 retrieval surfaces
//! authoritative passages (`path#Lstart-Lend`), `YYYY-MM-DD` freshness dates,
//! and potential dated contradictions across project briefs, errata logs, and
//! the 168-paper tracked `research/texts/` corpus.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const K1: f64 = 1.5;
const B: f64 = 0.75;

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "are", "was", "were", "been",
    "have", "has", "had", "will", "would", "could", "should", "can", "may", "not", "but", "all",
    "any", "each", "per", "its", "our", "your", "their", "what", "when", "where", "which", "who",
    "how", "why", "than", "then", "also", "only", "such", "more", "most", "some", "other",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoutHit {
    pub doc_id: String,
    pub citation: String,
    pub line_start: usize,
    pub line_end: usize,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numeric_tokens: Vec<String>,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatedConflictCandidate {
    pub citation_a: String,
    pub as_of_a: String,
    pub numbers_a: Vec<String>,
    pub citation_b: String,
    pub as_of_b: String,
    pub numbers_b: Vec<String>,
    pub shared_terms: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoutReport {
    pub query: String,
    pub documents_indexed: usize,
    pub chunks_indexed: usize,
    pub hits: Vec<ScoutHit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dated_conflict_candidates: Vec<DatedConflictCandidate>,
}

#[derive(Clone, Debug)]
struct Chunk {
    doc_id: String,
    line_start: usize,
    line_end: usize,
    excerpt: String,
    as_of_hint: Option<String>,
    numeric_tokens: Vec<String>,
    term_freqs: BTreeMap<String, usize>,
    token_len: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ScoutIndex {
    doc_count: usize,
    chunks: Vec<Chunk>,
    doc_freq: BTreeMap<String, usize>,
    avg_chunk_len: f64,
}

pub fn tokenize_bm25(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            let tok = std::mem::take(&mut cur);
            if (tok.len() >= 2 || tok.bytes().all(|b| b.is_ascii_digit()))
                && !STOPWORDS.contains(&tok.as_str())
            {
                out.push(tok);
            }
        }
    }
    if !cur.is_empty()
        && (cur.len() >= 2 || cur.bytes().all(|b| b.is_ascii_digit()))
        && !STOPWORDS.contains(&cur.as_str())
    {
        out.push(cur);
    }
    out
}

/// Extract the latest ISO-8601 `YYYY-MM-DD` date token appearing in `text`, if any.
pub fn extract_iso_date(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let mut best: Option<String> = None;
    for i in 0..=(bytes.len() - 10) {
        let s = &bytes[i..i + 10];
        let is_date = s[0].is_ascii_digit()
            && s[1].is_ascii_digit()
            && s[2].is_ascii_digit()
            && s[3].is_ascii_digit()
            && s[4] == b'-'
            && s[5].is_ascii_digit()
            && s[6].is_ascii_digit()
            && s[7] == b'-'
            && s[8].is_ascii_digit()
            && s[9].is_ascii_digit();
        if is_date {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after_ok = i + 10 == bytes.len() || !bytes[i + 10].is_ascii_alphanumeric();
            if before_ok && after_ok {
                let cand = String::from_utf8_lossy(s).into_owned();
                if cand.starts_with("19") || cand.starts_with("20") {
                    best = Some(match best {
                        Some(prev) if prev > cand => prev,
                        _ => cand,
                    });
                }
            }
        }
    }
    best
}

fn extract_numeric_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in text.split_whitespace() {
        let trimmed = raw.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '(' | ')' | '[' | ']'));
        if trimmed.is_empty() || extract_iso_date(trimmed).is_some() {
            continue;
        }
        if trimmed.chars().any(|c| c.is_ascii_digit()) && trimmed.len() <= 18 && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

impl ScoutIndex {
    /// Build an in-memory BM25 index over `(doc_id, full_text)` pairs using
    /// overlapping line windows (`window_lines`, minimum 4).
    pub fn from_documents(docs: &[(String, String)], window_lines: usize) -> Self {
        let win = window_lines.max(4);
        let stride = (win * 2 / 3).max(2);
        let mut chunks = Vec::new();
        let mut doc_freq: BTreeMap<String, usize> = BTreeMap::new();
        let mut total_tokens = 0usize;

        for (doc_id, content) in docs {
            let lines: Vec<&str> = content.lines().collect();
            if lines.is_empty() {
                continue;
            }
            // Carry document-level header date (first 5 lines) as fallback `as_of_hint`.
            let header_preview = lines.iter().take(5).copied().collect::<Vec<_>>().join("\n");
            let doc_date = extract_iso_date(&header_preview);

            let mut start = 0usize;
            while start < lines.len() {
                let end = (start + win).min(lines.len());
                let slice = &lines[start..end];
                let excerpt = slice.join("\n");
                if !excerpt.trim().is_empty() {
                    let toks = tokenize_bm25(&excerpt);
                    let mut tf: BTreeMap<String, usize> = BTreeMap::new();
                    for t in &toks {
                        *tf.entry(t.clone()).or_default() += 1;
                    }
                    for unique_term in tf.keys() {
                        *doc_freq.entry(unique_term.clone()).or_default() += 1;
                    }
                    total_tokens += toks.len();
                    chunks.push(Chunk {
                        doc_id: doc_id.clone(),
                        line_start: start + 1,
                        line_end: end,
                        as_of_hint: extract_iso_date(&excerpt).or_else(|| doc_date.clone()),
                        numeric_tokens: extract_numeric_tokens(&excerpt),
                        excerpt,
                        term_freqs: tf,
                        token_len: toks.len().max(1),
                    });
                }
                if end == lines.len() {
                    break;
                }
                start += stride;
            }
        }

        let avg_chunk_len = if chunks.is_empty() {
            1.0
        } else {
            total_tokens as f64 / chunks.len() as f64
        };

        Self {
            doc_count: docs.len(),
            chunks,
            doc_freq,
            avg_chunk_len,
        }
    }

    pub fn search(&self, query: &str, top_k: usize) -> ScoutReport {
        let q_terms: Vec<String> = {
            let mut seen = BTreeSet::new();
            tokenize_bm25(query)
                .into_iter()
                .filter(|t| seen.insert(t.clone()))
                .collect()
        };
        let n_chunks = self.chunks.len() as f64;
        let mut scored: Vec<(f64, usize)> = Vec::new();

        for (idx, ch) in self.chunks.iter().enumerate() {
            let mut score = 0.0;
            for term in &q_terms {
                let tf = ch.term_freqs.get(term).copied().unwrap_or(0);
                if tf == 0 {
                    continue;
                }
                let df = self.doc_freq.get(term).copied().unwrap_or(1) as f64;
                let idf = ((n_chunks - df + 0.5) / (df + 0.5) + 1.0).ln();
                let tf_f = tf as f64;
                let norm = tf_f + K1 * (1.0 - B + B * (ch.token_len as f64 / self.avg_chunk_len));
                score += idf * (tf_f * (K1 + 1.0)) / norm;
            }
            if score > 0.0 {
                scored.push((score, idx));
            }
        }

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });

        let mut hits = Vec::new();
        let mut covered_spans: Vec<(&str, usize, usize)> = Vec::new();
        for (sc, idx) in scored {
            if hits.len() >= top_k.max(1) {
                break;
            }
            let ch = &self.chunks[idx];
            // Deduplicate heavily overlapping windows from the same document.
            let overlaps = covered_spans.iter().any(|&(d, s, e)| {
                d == ch.doc_id && ch.line_start <= e && s <= ch.line_end && {
                    let inter = ch.line_end.min(e).saturating_sub(ch.line_start.max(s)) + 1;
                    let len = ch.line_end - ch.line_start + 1;
                    inter * 2 >= len
                }
            });
            if overlaps {
                continue;
            }
            covered_spans.push((ch.doc_id.as_str(), ch.line_start, ch.line_end));
            hits.push(ScoutHit {
                doc_id: ch.doc_id.clone(),
                citation: format!("{}#L{}-L{}", ch.doc_id, ch.line_start, ch.line_end),
                line_start: ch.line_start,
                line_end: ch.line_end,
                score: (sc * 1e4).round() / 1e4,
                as_of_hint: ch.as_of_hint.clone(),
                numeric_tokens: ch.numeric_tokens.clone(),
                excerpt: ch.excerpt.clone(),
            });
        }

        // Surface dated conflict candidates among top hits from distinct documents/dates.
        let mut dated_conflict_candidates = Vec::new();
        for i in 0..hits.len() {
            for j in (i + 1)..hits.len() {
                let a = &hits[i];
                let b = &hits[j];
                let (Some(da), Some(db)) = (&a.as_of_hint, &b.as_of_hint) else {
                    continue;
                };
                if a.doc_id == b.doc_id && da == db {
                    continue;
                }
                if a.numeric_tokens.is_empty()
                    || b.numeric_tokens.is_empty()
                    || a.numeric_tokens == b.numeric_tokens
                {
                    continue;
                }
                let ta: BTreeSet<String> = tokenize_bm25(&a.excerpt)
                    .into_iter()
                    .filter(|t| !t.bytes().all(|x| x.is_ascii_digit()))
                    .collect();
                let tb: BTreeSet<String> = tokenize_bm25(&b.excerpt)
                    .into_iter()
                    .filter(|t| !t.bytes().all(|x| x.is_ascii_digit()))
                    .collect();
                let shared: Vec<String> = ta.intersection(&tb).take(6).cloned().collect();
                if shared.len() >= 2 && da != db {
                    dated_conflict_candidates.push(DatedConflictCandidate {
                        citation_a: a.citation.clone(),
                        as_of_a: da.clone(),
                        numbers_a: a.numeric_tokens.clone(),
                        citation_b: b.citation.clone(),
                        as_of_b: db.clone(),
                        numbers_b: b.numeric_tokens.clone(),
                        shared_terms: shared,
                    });
                }
            }
        }

        ScoutReport {
            query: query.to_string(),
            documents_indexed: self.doc_count,
            chunks_indexed: self.chunks.len(),
            hits,
            dated_conflict_candidates,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_relevant_passages_and_flags_dated_contradictions_with_exact_line_citations() {
        let docs = vec![
            (
                "battery_2025_10.md".to_string(),
                "Date: 2025-10-12\nBattery continuous output power cap is 80 W at 25 C.".to_string(),
            ),
            (
                "cold_errata.log".to_string(),
                "Date: 2026-05-03\nCold-weather flight erratum: battery continuous output power cap is derated to 64 W.".to_string(),
            ),
            (
                "unrelated.md".to_string(),
                "Ground control tablet uses waypoint editor UI.".to_string(),
            ),
        ];
        let idx = ScoutIndex::from_documents(&docs, 8);
        let rep = idx.search("battery continuous power cap erratum", 5);
        assert_eq!(rep.hits.len(), 2);
        assert_eq!(rep.hits[0].doc_id, "cold_errata.log");
        assert_eq!(rep.hits[0].citation, "cold_errata.log#L1-L2");
        assert_eq!(rep.dated_conflict_candidates.len(), 1);
        assert_eq!(rep.dated_conflict_candidates[0].as_of_a, "2026-05-03");
        assert_eq!(rep.dated_conflict_candidates[0].as_of_b, "2025-10-12");
    }
}
