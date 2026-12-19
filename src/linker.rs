use crate::config::Config;
use crate::embeddings::{EmbeddingCache, ModelSpec, cosine_sim, ensure_section_embeddings};
use crate::parser::{ParsedFile, ParsedSection};
use crate::storage::{
    CrossProjectShadow, FileShadow, SectionShadow, ShadowLink, VaultCache, discover_subprojects,
    load_folder_shadow, path_is_in_subproject, prune_subproject_shadow_files, save_cross_shadow,
    save_folder_shadow, split_folder_and_name, sync_vault_cache,
};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Pluggable linking strategy interface
pub trait Linker {
    fn name(&self) -> &'static str;
    fn compute_file_shadow(
        &self,
        source: &ParsedFile,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> FileShadow;
}

/// Field-weighted BM25F + Bigram Keyphrase corpus index built from parsed vault sections.
pub struct CorpusIndex {
    pub docs: Vec<IndexedSection>,
    pub idf: HashMap<String, f64>,
    pub avg_doc_len: f64,
    doc_index_by_id: HashMap<String, usize>,
    target_index: OnceLock<TargetIndex>,
}

struct TargetIndex {
    postings: HashMap<String, Vec<(usize, f64)>>,
    tag_docs: HashMap<String, Vec<usize>>,
    norms: Vec<f64>,
}

pub struct IndexedSection {
    pub rel_path: String,
    pub folder: String,
    pub node_id: String,
    pub hash: String,
    pub file_title: String,
    pub section_title: String,
    pub anchor: String,
    /// Stemmed token sequence for word-boundary phrase matching
    pub body_tokens: Vec<String>,
    /// Stemmed section title tokens
    pub title_tokens: Vec<String>,
    /// Stemmed file title tokens
    pub file_title_tokens: Vec<String>,
    /// Stemmed filename stem tokens (e.g. "king-aurelius" -> ["king", "aureliu"])
    pub file_stem_tokens: Vec<String>,
    /// Raw file stem display label
    pub file_stem: String,
    /// Frontmatter aliases as (raw_alias, stemmed_tokens)
    pub alias_tokens: Vec<(String, Vec<String>)>,
    /// True for the first (primary) section of a file (preamble or first heading)
    pub is_primary_section: bool,
    /// Field-weighted term frequency (title/heading tokens weighted 2.5x, body 1.0x, bigrams 1.4x)
    pub tf: HashMap<String, f64>,
    pub len: usize,
    pub tags: HashSet<String>,
}

#[derive(Default)]
struct Overlap<'a> {
    dot: f64,
    max_idf: f64,
    bigram_idf: f64,
    terms: Vec<(&'a str, f64)>,
}

impl CorpusIndex {
    pub fn build(files: &BTreeMap<String, ParsedFile>) -> Self {
        let mut docs = Vec::new();
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut total_len: usize = 0;

        for file in files.values() {
            let (folder, file_name) = split_folder_and_name(&file.rel_path);
            let file_title_tokens = tokenize_stemmed(&file.title);
            let file_stem = Path::new(file_name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file.title.clone());
            let file_stem_tokens = tokenize_stemmed(&file_stem);
            let alias_tokens: Vec<(String, Vec<String>)> = file
                .aliases
                .iter()
                .map(|a| (a.clone(), tokenize_stemmed(a)))
                .filter(|(_, toks)| !toks.is_empty())
                .collect();

            for (sec_idx, sec) in file.sections.iter().enumerate() {
                let is_primary_section = sec_idx == 0;
                let title_tokens = tokenize_stemmed(&sec.title);
                let body_tokens = tokenize_stemmed(&sec.text);
                let len = body_tokens.len();
                total_len += len;

                let mut tf: HashMap<String, f64> = HashMap::new();

                // Body unigrams (weight 1.0)
                for tok in &body_tokens {
                    *tf.entry(tok.clone()).or_insert(0.0) += 1.0;
                }
                // Section heading tokens (BM25F field boost: +2.0)
                for tok in &title_tokens {
                    *tf.entry(tok.clone()).or_insert(0.0) += 2.0;
                }
                // File title tokens (BM25F field boost: +1.0)
                for tok in &file_title_tokens {
                    *tf.entry(tok.clone()).or_insert(0.0) += 1.0;
                }
                // Index filename stem & frontmatter aliases on the primary section so TargetIndex discovers them
                if is_primary_section {
                    for tok in &file_stem_tokens {
                        *tf.entry(tok.clone()).or_insert(0.0) += 1.0;
                    }
                    for (_, atoks) in &alias_tokens {
                        for tok in atoks {
                            *tf.entry(tok.clone()).or_insert(0.0) += 1.5;
                        }
                    }
                }
                // Bigram keyphrases from body & heading (captures multi-word entities like "design system", "elk stack")
                for pair in body_tokens.windows(2) {
                    let bg = format!("{}_{}", pair[0], pair[1]);
                    *tf.entry(bg).or_insert(0.0) += 1.2;
                }
                for pair in title_tokens.windows(2) {
                    let bg = format!("{}_{}", pair[0], pair[1]);
                    *tf.entry(bg).or_insert(0.0) += 2.0;
                }

                for term in tf.keys() {
                    *df.entry(term.clone()).or_insert(0) += 1;
                }

                docs.push(IndexedSection {
                    rel_path: file.rel_path.clone(),
                    folder: folder.to_string(),
                    node_id: ParsedFile::node_id(&file.rel_path, &sec.anchor),
                    hash: sec.hash.clone(),
                    file_title: file.title.clone(),
                    section_title: sec.title.clone(),
                    anchor: sec.anchor.clone(),
                    body_tokens,
                    title_tokens,
                    file_title_tokens: file_title_tokens.clone(),
                    file_stem_tokens: file_stem_tokens.clone(),
                    file_stem: file_stem.clone(),
                    alias_tokens: if is_primary_section {
                        alias_tokens.clone()
                    } else {
                        Vec::new()
                    },
                    is_primary_section,
                    tf,
                    len,
                    tags: sec.tags.iter().cloned().collect(),
                });
            }
        }

        let n = docs.len().max(1) as f64;
        let mut idf = HashMap::with_capacity(df.len());
        for (term, doc_freq) in df {
            let df_f = doc_freq as f64;
            let val = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln();
            idf.insert(term, val.max(0.0));
        }

        let avg_doc_len = (total_len as f64 / n).max(1.0);
        let doc_index_by_id: HashMap<String, usize> = docs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.node_id.clone(), i))
            .collect();
        Self {
            docs,
            idf,
            avg_doc_len,
            doc_index_by_id,
            target_index: OnceLock::new(),
        }
    }

    fn target_index(&self) -> &TargetIndex {
        self.target_index.get_or_init(|| {
            let mut postings: HashMap<String, Vec<(usize, f64)>> =
                HashMap::with_capacity(self.idf.len());
            let mut tag_docs: HashMap<String, Vec<usize>> = HashMap::new();
            let mut norms = Vec::with_capacity(self.docs.len());

            for (id, doc) in self.docs.iter().enumerate() {
                let mut norm_sq = 0.0;
                for (term, freq) in &doc.tf {
                    let weight = (1.0 + freq.ln()) * self.idf[term];
                    if !term.contains('_') {
                        norm_sq += weight * weight;
                    }
                    if let Some(list) = postings.get_mut(term) {
                        list.push((id, weight));
                    } else {
                        postings.insert(term.clone(), vec![(id, weight)]);
                    }
                }
                norms.push(norm_sq.sqrt());
                for tag in &doc.tags {
                    if let Some(list) = tag_docs.get_mut(tag) {
                        list.push(id);
                    } else {
                        tag_docs.insert(tag.clone(), vec![id]);
                    }
                }
            }

            TargetIndex {
                postings,
                tag_docs,
                norms,
            }
        })
    }

    // Title mentions also share a token because target TF includes both titles.
    fn candidates<'a>(
        &'a self,
        terms: &'a HashMap<&str, f64>,
        bigrams: &'a HashSet<String>,
        tags: &HashSet<&str>,
        semantic: bool,
    ) -> HashMap<usize, Overlap<'a>> {
        let index = self.target_index();
        let mut matches = if semantic {
            // Embedding-only matches have no lexical prerequisites.
            let mut m = HashMap::with_capacity(self.docs.len());
            m.extend((0..self.docs.len()).map(|id| (id, Overlap::default())));
            m
        } else {
            HashMap::new()
        };
        for tag in tags {
            for &id in index.tag_docs.get(*tag).into_iter().flatten() {
                matches.entry(id).or_default();
            }
        }
        for (&term, &weight) in terms {
            for &(id, target_weight) in index.postings.get(term).into_iter().flatten() {
                let hit = matches.entry(id).or_default();
                let contribution = weight * target_weight;
                hit.dot += contribution;
                hit.max_idf = hit.max_idf.max(self.idf[term]);
                hit.terms.push((term, contribution));
            }
        }
        for term in bigrams {
            for &(id, _) in index.postings.get(term).into_iter().flatten() {
                let hit = matches.entry(id).or_default();
                hit.bigram_idf += self.idf[term];
                hit.terms.push((term, self.idf[term] * 2.0));
            }
        }
        matches
    }

    /// Score a free-text query against indexed sections using the inverted index + BM25F + word-boundary title matching.
    pub fn score_query(&self, query: &str) -> Vec<(String, f64, Vec<String>)> {
        let q_tokens = tokenize_stemmed(query);
        if q_tokens.is_empty() {
            return Vec::new();
        }
        let mut q_terms: HashSet<String> = q_tokens.iter().cloned().collect();
        for pair in q_tokens.windows(2) {
            q_terms.insert(format!("{}_{}", pair[0], pair[1]));
        }

        // Collect only candidate documents that match at least one query term in postings
        // (title, file title, stem, and alias tokens are all indexed into `doc.tf` / `postings`).
        let index = self.target_index();
        let mut candidate_ids: HashSet<usize> = HashSet::new();
        for term in &q_terms {
            if let Some(list) = index.postings.get(term) {
                for &(id, _) in list {
                    candidate_ids.insert(id);
                }
            }
        }

        let k1 = 1.5;
        let b = 0.75;

        let mut results = Vec::with_capacity(candidate_ids.len());
        for id in candidate_ids {
            let doc = &self.docs[id];
            let mut score = 0.0;
            let mut matched = Vec::new();

            for term in &q_terms {
                let idf = self.idf.get(term).copied().unwrap_or(0.5);
                if let Some(&freq) = doc.tf.get(term) {
                    let denom = freq + k1 * (1.0 - b + b * (doc.len as f64 / self.avg_doc_len));
                    score += idf * (freq * (k1 + 1.0)) / denom;
                    if !term.contains('_') {
                        matched.push(term.clone());
                    }
                }
                // Strict word-boundary token match (never matches "ast" inside "elastyczność"!)
                let term_str = term.as_str();
                if doc.title_tokens.iter().any(|t| t == term_str) {
                    score += idf * 1.4;
                } else if doc
                    .alias_tokens
                    .iter()
                    .any(|(_, toks)| toks.iter().any(|t| t == term_str))
                {
                    score += idf * 1.1;
                } else if doc
                    .file_title_tokens
                    .iter()
                    .chain(doc.file_stem_tokens.iter())
                    .any(|t| t == term_str)
                {
                    score += idf * 0.7;
                }
            }

            if score > 0.0 {
                matched.sort();
                matched.dedup();
                results.push((doc.node_id.clone(), score, matched));
            }
        }

        results.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        results
    }
}

/// Option 1: Zero-ML Graph-Native Linker (BM25F + Stemming + Bigram Keyphrases + Adamic-Adar 2-Hop)
pub struct LexicalLinker;

impl Linker for LexicalLinker {
    fn name(&self) -> &'static str {
        "graph-native"
    }

    fn compute_file_shadow(
        &self,
        source: &ParsedFile,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> FileShadow {
        compute_file_shadow_impl(source, corpus, cfg, None, self.name())
    }
}

/// Strategy C: Hybrid Linker (Graph-Native + Optional Local Multilingual Embeddings)
pub struct HybridLinker<'a> {
    pub embeddings: &'a EmbeddingCache,
    pub spec: ModelSpec,
}

impl<'a> Linker for HybridLinker<'a> {
    fn name(&self) -> &'static str {
        "hybrid"
    }

    fn compute_file_shadow(
        &self,
        source: &ParsedFile,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> FileShadow {
        compute_file_shadow_impl(
            source,
            corpus,
            cfg,
            Some((self.embeddings, self.spec)),
            self.name(),
        )
    }
}

fn compute_file_shadow_impl(
    source: &ParsedFile,
    corpus: &CorpusIndex,
    cfg: &Config,
    emb_ctx: Option<(&EmbeddingCache, ModelSpec)>,
    strategy_name: &str,
) -> FileShadow {
    let (src_folder, _) = split_folder_and_name(&source.rel_path);
    let mut sections_map = BTreeMap::new();

    for sec in &source.sections {
        let links = score_section_impl(
            source,
            src_folder,
            sec,
            corpus,
            cfg,
            emb_ctx,
            strategy_name,
            None,
        );
        sections_map.insert(
            sec.anchor.clone(),
            SectionShadow {
                hash: sec.hash.clone(),
                links,
            },
        );
    }

    FileShadow {
        hash: source.hash.clone(),
        sections: sections_map,
    }
}

fn contains_token_phrase(haystack: &[String], needle: &[String]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

// `emb_ctx` and `target_filter` are optional concerns threaded through from the
// two call sites; bundling them would obscure the scoring pipeline's data flow.
#[allow(clippy::too_many_arguments)]
fn score_section_impl(
    source: &ParsedFile,
    src_folder: &str,
    sec: &ParsedSection,
    corpus: &CorpusIndex,
    cfg: &Config,
    emb_ctx: Option<(&EmbeddingCache, ModelSpec)>,
    strategy_name: &str,
    target_filter: Option<&dyn Fn(&IndexedSection) -> bool>,
) -> Vec<ShadowLink> {
    let src_node_id = ParsedFile::node_id(&source.rel_path, &sec.anchor);
    let owned_tokens;
    let (src_body_tokens, src_title_tokens): (&[String], &[String]) =
        if let Some(&idx) = corpus.doc_index_by_id.get(&src_node_id) {
            let indexed = &corpus.docs[idx];
            (&indexed.body_tokens, &indexed.title_tokens)
        } else {
            owned_tokens = (tokenize_stemmed(&sec.text), tokenize_stemmed(&sec.title));
            (&owned_tokens.0, &owned_tokens.1)
        };
    let src_emb = emb_ctx.and_then(|(c, _)| c.vectors.get(&sec.hash));
    if src_body_tokens.is_empty() && sec.tags.is_empty() && src_emb.is_none() {
        return Vec::new();
    }

    let mut src_tf: HashMap<&str, f64> = HashMap::new();
    let mut src_bigrams: HashSet<String> = HashSet::new();
    for tok in src_body_tokens {
        *src_tf.entry(tok.as_str()).or_insert(0.0) += 1.0;
    }
    for tok in src_title_tokens {
        *src_tf.entry(tok.as_str()).or_insert(0.0) += 2.0;
    }
    for pair in src_body_tokens.windows(2) {
        src_bigrams.insert(format!("{}_{}", pair[0], pair[1]));
    }
    for pair in src_title_tokens.windows(2) {
        src_bigrams.insert(format!("{}_{}", pair[0], pair[1]));
    }

    let src_tags: HashSet<&str> = sec.tags.iter().map(|s| s.as_str()).collect();
    let max_idf = ((corpus.docs.len().max(2) as f64) + 1.0).ln();

    // Compute BM25F unigram TF-IDF norm for source (bigrams scored separately so they never dilute cosine)
    let mut src_vec: HashMap<&str, f64> = HashMap::new();
    let mut src_norm_sq = 0.0;
    for (&term, &freq) in &src_tf {
        let idf = corpus.idf.get(term).copied().unwrap_or(0.0);
        if idf <= 0.0 {
            continue;
        }
        let w = (1.0 + freq.ln()) * idf;
        src_vec.insert(term, w);
        src_norm_sq += w * w;
    }
    let src_norm = src_norm_sq.sqrt();

    let mut candidates: Vec<ShadowLink> = Vec::new();

    let target_index = corpus.target_index();
    let matches = corpus.candidates(&src_vec, &src_bigrams, &src_tags, src_emb.is_some());
    for (id, overlap) in matches {
        let target = &corpus.docs[id];
        // Skip same-file sections (already structurally connected)
        if target.rel_path == source.rel_path {
            continue;
        }
        if let Some(filter) = target_filter
            && !filter(target)
        {
            continue;
        }

        let mut shared_terms = overlap.terms;
        let max_shared_rel_idf = overlap.max_idf / max_idf;
        let bigram_boost = (0.14 * overlap.bigram_idf / max_idf).min(0.28);
        let norm = src_norm * target_index.norms[id];
        let cosine = if norm > 0.0 { overlap.dot / norm } else { 0.0 };

        // 2. Word-boundary, relative-IDF-gated section/file title mention boost
        // Works across both tiny (3-file) and large (5000-file) vaults while blocking generic words & substring bugs.
        let mut mention_boost = 0.0;
        let mut mentioned_label: Option<&str> = None;
        let check_phrase = |phrase: &[String]| -> Option<f64> {
            if phrase.is_empty() || !contains_token_phrase(src_body_tokens, phrase) {
                return None;
            }
            let avg_idf = phrase
                .iter()
                .map(|t| corpus.idf.get(t).copied().unwrap_or(0.0))
                .sum::<f64>()
                / phrase.len() as f64;
            let rel_idf = avg_idf / max_idf;
            if phrase.len() >= 2 && rel_idf >= 0.35 {
                Some((0.26 + rel_idf * 0.16).min(0.42))
            } else if phrase.len() == 1 && rel_idf >= 0.62 {
                Some(0.28)
            } else {
                None
            }
        };

        if let Some(boost) = check_phrase(&target.title_tokens) {
            mention_boost = boost;
            mentioned_label = Some(&target.section_title);
        } else if target.is_primary_section {
            if let Some(boost) = check_phrase(&target.file_title_tokens) {
                mention_boost = boost;
                mentioned_label = Some(&target.file_title);
            } else if let Some(boost) = check_phrase(&target.file_stem_tokens) {
                mention_boost = boost;
                mentioned_label = Some(&target.file_stem);
            } else {
                for (raw_alias, atoks) in &target.alias_tokens {
                    if let Some(boost) = check_phrase(atoks) {
                        mention_boost = boost;
                        mentioned_label = Some(raw_alias.as_str());
                        break;
                    }
                }
            }
        }

        // 3. Shared tags boost
        let mut shared_tags: Vec<&str> = target
            .tags
            .iter()
            .filter(|t| src_tags.contains(t.as_str()))
            .map(|s| s.as_str())
            .collect();
        shared_tags.sort_unstable();
        let tag_boost = (shared_tags.len() as f64 * 0.12).min(0.30);

        // Suppress weak 1-word accidental overlap only when that single word is generic (low rel_idf)
        let lex_raw = if shared_terms.len() <= 1
            && max_shared_rel_idf < 0.62
            && mention_boost == 0.0
            && tag_boost == 0.0
            && bigram_boost == 0.0
        {
            0.0
        } else {
            cosine + bigram_boost + mention_boost + tag_boost
        };

        // 4. Optional local embedding semantic similarity (Strategy C)
        let mut emb_cos = 0.0;
        let mut emb_score = 0.0;
        if let (Some(se), Some((c, spec))) = (src_emb, emb_ctx)
            && let Some(te) = c.vectors.get(&target.hash)
        {
            emb_cos = cosine_sim(se, te);
            emb_score = spec.normalize_cosine(emb_cos);
        }

        let mut raw_score = if emb_ctx.is_some() {
            lex_raw.max(emb_score * 0.85) + 0.25 * lex_raw.min(emb_score)
        } else {
            lex_raw
        };

        if raw_score <= 0.0 {
            continue;
        }

        // 5. Mild cross-folder bridge bonus (kept gentle so same-folder siblings aren't crowded out)
        let cross_folder = target.folder != src_folder;
        if cross_folder {
            raw_score *= 1.0 + (cfg.cross_folder_bonus - 1.0) * 0.4;
        }

        let final_score = (raw_score.min(1.0) * 1000.0).round() / 1000.0;
        if final_score < cfg.min_link_score {
            continue;
        }

        // Build concise provenance reason
        shared_terms.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let top_terms: Vec<String> = shared_terms
            .iter()
            .take(3)
            .map(|(t, _)| t.replace('_', " "))
            .collect();

        let mut reason_parts = Vec::new();
        if let Some(lbl) = mentioned_label {
            reason_parts.push(format!("mentions '{lbl}'"));
        }
        if !top_terms.is_empty() {
            reason_parts.push(format!("terms: {}", top_terms.join(", ")));
        }
        if !shared_tags.is_empty() {
            reason_parts.push(format!("tags: #{}", shared_tags.join(", #")));
        }
        if emb_score > 0.0 {
            reason_parts.push(format!("semantic(cos={emb_cos:.2})"));
        }
        let reason = if reason_parts.is_empty() {
            "lexical overlap".to_string()
        } else {
            reason_parts.join("; ")
        };

        candidates.push(ShadowLink {
            to: target.node_id.clone(),
            score: final_score,
            strategy: strategy_name.to_string(),
            reason,
        });
    }

    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.to.cmp(&b.to))
    });
    if let Some(top_score) = candidates.first().map(|c| c.score)
        && cfg.min_relative_score > 0.0
    {
        let rel_floor = (top_score * cfg.min_relative_score).max(cfg.min_link_score);
        candidates.retain(|c| c.score >= rel_floor);
    }
    candidates.truncate(cfg.max_links_per_section);
    candidates
}

/// Pass 2 (Graph-Native): Adamic-Adar 2-hop link prediction over Pass 1 file-level topology.
/// Connects files that share multiple rare (low-degree) neighbors in the Pass 1 graph.
fn add_adamic_adar_predictions(
    all_shadows: &mut BTreeMap<String, FileShadow>,
    cache: &VaultCache,
    scoped_files: &BTreeSet<String>,
    cfg: &Config,
) {
    // Build undirected file-level adjacency graph from high-confidence Pass 1 shadow links
    // Stable summation order prevents floating-point noise from deciding tied bridges.
    let mut adj: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (src_rel, fshadow) in all_shadows.iter() {
        for sec in fshadow.sections.values() {
            for link in &sec.links {
                if link.strategy == "graph-aa" || link.score < 0.30 {
                    continue;
                }
                let tgt_file = link.to.split('#').next().unwrap_or(&link.to).to_string();
                if tgt_file != *src_rel && cache.files.contains_key(&tgt_file) {
                    adj.entry(src_rel.clone())
                        .or_default()
                        .insert(tgt_file.clone());
                    adj.entry(tgt_file).or_default().insert(src_rel.clone());
                }
            }
        }
    }

    for src_rel in scoped_files {
        let Some(src_neighbors) = adj.get(src_rel) else {
            continue;
        };
        if src_neighbors.len() < 2 {
            continue;
        }

        // Accumulate Adamic-Adar score for every 2-hop candidate file
        let mut aa_scores: HashMap<String, (f64, Vec<String>)> = HashMap::new();
        for mid in src_neighbors {
            let Some(mid_nbrs) = adj.get(mid) else {
                continue;
            };
            let deg = mid_nbrs.len();
            if !(2..=25).contains(&deg) {
                // Skip giant generic hubs to prevent noisy 2-hop triangles
                continue;
            }
            let contribution = 1.0 / ((deg as f64) + 1.0).ln();
            for cand in mid_nbrs {
                if cand == src_rel || src_neighbors.contains(cand) {
                    continue;
                }
                let entry = aa_scores
                    .entry(cand.clone())
                    .or_insert_with(|| (0.0, Vec::new()));
                entry.0 += contribution;
                entry.1.push(mid.clone());
            }
        }

        // Keep only strong 2-hop bridges (at least 2 shared rare neighbors, AA >= 0.90)
        let mut predicted: Vec<(String, f64, Vec<String>)> = aa_scores
            .into_iter()
            .filter(|(_, (aa, vias))| vias.len() >= 2 && *aa >= 0.90)
            .map(|(cand, (aa, vias))| (cand, (aa / 3.0).clamp(0.25, 0.85), vias))
            .collect();

        predicted.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        predicted.truncate(2);

        let primary_anchor = cache
            .files
            .get(src_rel)
            .and_then(|pf| pf.sections.first())
            .map(|s| s.anchor.as_str());
        let Some(shadow) = all_shadows.get_mut(src_rel) else {
            continue;
        };
        let section = match primary_anchor {
            Some(a) if shadow.sections.contains_key(a) => shadow.sections.get_mut(a),
            _ => shadow.sections.values_mut().next(),
        };
        let Some(section) = section else {
            continue;
        };
        append_predictions(section, predicted, cfg);
    }
}

fn append_predictions(
    sec_shadow: &mut SectionShadow,
    predicted: Vec<(String, f64, Vec<String>)>,
    cfg: &Config,
) {
    for (tgt_file, score, mut vias) in predicted {
        // Predictions may fill unused slots, never evict direct matches.
        if sec_shadow.links.len() >= cfg.max_links_per_section {
            break;
        }
        if score < cfg.min_link_score {
            continue;
        }
        let already_linked = sec_shadow
            .links
            .iter()
            .any(|l| l.to.split('#').next().unwrap_or(&l.to) == tgt_file);
        if already_linked {
            continue;
        }
        vias.sort();
        vias.truncate(2);
        let via_names: Vec<&str> = vias
            .iter()
            .map(|v| v.rsplit('/').next().unwrap_or(v.as_str()))
            .collect();
        sec_shadow.links.push(ShadowLink {
            to: tgt_file,
            score: (score * 1000.0).round() / 1000.0,
            strategy: "graph-aa".to_string(),
            reason: format!("2-hop graph (via: {})", via_names.join(", ")),
        });
    }
    sec_shadow.links.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

#[derive(Debug, Clone)]
pub struct UpdateReport {
    pub reparsed_files: usize,
    pub updated_shadow_files: Vec<String>,
    pub removed_files: usize,
    pub total_shadow_links_written: usize,
    pub discovered_subprojects: Vec<String>,
}

/// Determine which direct project owns `rel_path`: returns the sub-project path (e.g. "Praca")
/// or "" if the file belongs directly to the parent vault root.
pub fn project_for_path<'a>(rel_path: &str, subprojects: &'a [String]) -> &'a str {
    for sp in subprojects {
        if path_is_in_subproject(rel_path, sp) {
            return sp.as_str();
        }
    }
    ""
}

/// Recursively load parsed files from `vault_root` and all nested sub-projects,
/// normalizing `rel_path` to be relative to `vault_root`.
pub fn load_aggregated_files(
    vault_root: &Path,
    cfg: &Config,
) -> Result<BTreeMap<String, ParsedFile>> {
    let mut all_files = load_or_build_cache(vault_root, cfg)?.files;
    let subprojects = discover_subprojects(vault_root, cfg)?;
    for sp in subprojects {
        let sp_root = vault_root.join(&sp);
        let sp_cfg = Config::load_or_default(&sp_root)?;
        let sp_files = load_aggregated_files(&sp_root, &sp_cfg)?;
        for (rel, mut pf) in sp_files {
            let prefixed = format!("{sp}/{rel}");
            pf.rel_path = prefixed.clone();
            all_files.insert(prefixed, pf);
        }
    }
    Ok(all_files)
}

/// Compute cross-project shadow links allowed by `cfg` across `vault_root` and its direct `subprojects`.
fn compute_cross_project_shadows(
    vault_root: &Path,
    cfg: &Config,
    subprojects: &[String],
) -> Result<(CrossProjectShadow, usize)> {
    if subprojects.is_empty() || !cfg.has_any_cross_project_linking() {
        return Ok((CrossProjectShadow::default(), 0));
    }

    let all_files = load_aggregated_files(vault_root, cfg)?;
    if all_files.is_empty() {
        return Ok((CrossProjectShadow::default(), 0));
    }

    let corpus = CorpusIndex::build(&all_files);
    let emb_ctx = if cfg.embeddings {
        let spec = ModelSpec::from_name(&cfg.embedding_model)?;
        let ec = ensure_section_embeddings(vault_root, &all_files, spec)?;
        Some((ec, spec))
    } else {
        None
    };

    let strategy_name = if emb_ctx.is_some() {
        "hybrid"
    } else {
        "graph-native"
    };

    // Collect all project IDs present ("" for root + each direct subproject)
    let mut all_projects: Vec<&str> = Vec::with_capacity(subprojects.len() + 1);
    all_projects.push("");
    for sp in subprojects {
        all_projects.push(sp.as_str());
    }

    let mut cross_shadow = CrossProjectShadow::default();
    let mut total_links = 0usize;

    for (rel_path, parsed) in &all_files {
        let src_proj = project_for_path(rel_path, subprojects);
        let can_link_anywhere = all_projects
            .iter()
            .any(|&other| other != src_proj && cfg.projects_can_cross_link(src_proj, other));
        if !can_link_anywhere {
            continue;
        }

        let (src_folder, _) = split_folder_and_name(rel_path);
        let filter = |target: &IndexedSection| -> bool {
            let tgt_proj = project_for_path(&target.rel_path, subprojects);
            tgt_proj != src_proj && cfg.projects_can_cross_link(src_proj, tgt_proj)
        };

        let mut sections_map = BTreeMap::new();
        for sec in &parsed.sections {
            let links = score_section_impl(
                parsed,
                src_folder,
                sec,
                &corpus,
                cfg,
                emb_ctx.as_ref().map(|(ec, spec)| (ec, *spec)),
                strategy_name,
                Some(&filter),
            );
            if !links.is_empty() {
                total_links += links.len();
                sections_map.insert(
                    sec.anchor.clone(),
                    SectionShadow {
                        hash: sec.hash.clone(),
                        links,
                    },
                );
            }
        }

        if !sections_map.is_empty() {
            cross_shadow.files.insert(
                rel_path.clone(),
                FileShadow {
                    hash: parsed.hash.clone(),
                    sections: sections_map,
                },
            );
        }
    }

    Ok((cross_shadow, total_links))
}

fn load_unscoped_shadows(
    vault_root: &Path,
    cache: &VaultCache,
    files_to_link: &BTreeSet<String>,
    computed_shadows: &mut BTreeMap<String, FileShadow>,
) -> Result<()> {
    let folders: BTreeSet<_> = cache
        .files
        .keys()
        .filter(|path| !files_to_link.contains(*path))
        .map(|path| split_folder_and_name(path).0)
        .collect();
    for folder in folders {
        for (name, shadow) in load_folder_shadow(vault_root, folder)?.files {
            let path = if folder.is_empty() {
                name
            } else {
                format!("{folder}/{name}")
            };
            if cache
                .files
                .get(&path)
                .is_some_and(|file| file.hash == shadow.hash)
            {
                computed_shadows.entry(path).or_insert(shadow);
            }
        }
    }
    Ok(())
}

/// Run an incremental or full update on `target_path` (None = whole vault, Some = file or folder).
/// Automatically discovers child sub-projects (directories with their own `.shadow-md/`),
/// isolates their shadow links by default, and optionally computes cross-project links per `cfg`.
pub fn run_update(vault_root: &Path, cfg: &Config, target: Option<&Path>) -> Result<UpdateReport> {
    if cfg.embeddings && !cfg!(feature = "embeddings") {
        bail!(
            "embeddings = true is set, but this binary was built without `--features embeddings`. \
             Run with default graph-native strategy or rebuild with `--features embeddings`."
        );
    }

    let subprojects = discover_subprojects(vault_root, cfg)?;
    let _pruned = prune_subproject_shadow_files(vault_root, &subprojects)?;

    let mut scope_rel_paths = BTreeSet::new();
    let mut scope_prefix: Option<String> = None;

    if let Some(t) = target {
        let vault_canon = vault_root
            .canonicalize()
            .unwrap_or_else(|_| vault_root.to_path_buf());
        let abs = if t.is_absolute() {
            t.to_path_buf()
        } else {
            vault_canon.join(t)
        };
        if !abs.exists() {
            bail!("target path does not exist: {}", abs.display());
        }
        let abs_canon = abs.canonicalize().unwrap_or(abs);
        if !abs_canon.starts_with(&vault_canon) {
            bail!(
                "target path {} is outside vault root {}",
                abs_canon.display(),
                vault_canon.display()
            );
        }
        let rel = crate::parser::normalize_rel_path(&vault_canon, &abs_canon)?;

        // If target lies inside a discovered sub-project, delegate directly to that sub-project
        for sp in &subprojects {
            if path_is_in_subproject(&rel, sp) {
                let sub_root = vault_root.join(sp);
                let sub_cfg = Config::load_or_default(&sub_root)?;
                let sub_target: Option<PathBuf> = if rel == *sp {
                    None
                } else {
                    Some(PathBuf::from(
                        rel.strip_prefix(&format!("{sp}/")).unwrap_or(&rel),
                    ))
                };
                let mut sub_report = run_update(&sub_root, &sub_cfg, sub_target.as_deref())?;
                sub_report.updated_shadow_files = sub_report
                    .updated_shadow_files
                    .into_iter()
                    .map(|f| format!("{sp}/{f}"))
                    .collect();

                if cfg.has_any_cross_project_linking() {
                    let (cross, cross_links) =
                        compute_cross_project_shadows(vault_root, cfg, &subprojects)?;
                    save_cross_shadow(vault_root, &cross)?;
                    if !cross.files.is_empty() {
                        sub_report
                            .updated_shadow_files
                            .push(".shadow-md/_cross.json".to_string());
                        sub_report.total_shadow_links_written += cross_links;
                    }
                } else {
                    save_cross_shadow(vault_root, &CrossProjectShadow::default())?;
                }

                sub_report.discovered_subprojects = subprojects;
                return Ok(sub_report);
            }
        }

        if abs_canon.is_file() {
            scope_rel_paths.insert(rel);
        } else {
            scope_prefix = Some(rel);
        }
    }

    // Update any direct sub-projects covered by this update pass
    let mut total_reparsed = 0usize;
    let mut total_removed = 0usize;
    let mut total_links_written = 0usize;
    let mut updated_shadow_files = Vec::new();

    let subprojects_to_update: Vec<&String> = if target.is_none() {
        subprojects.iter().collect()
    } else if let Some(ref prefix) = scope_prefix {
        subprojects
            .iter()
            .filter(|sp| prefix.is_empty() || path_is_in_subproject(sp, prefix))
            .collect()
    } else {
        Vec::new()
    };

    for sp in subprojects_to_update {
        let sub_root = vault_root.join(sp);
        let sub_cfg = Config::load_or_default(&sub_root)?;
        let sub_report = run_update(&sub_root, &sub_cfg, None)?;
        total_reparsed += sub_report.reparsed_files;
        total_removed += sub_report.removed_files;
        total_links_written += sub_report.total_shadow_links_written;
        for f in sub_report.updated_shadow_files {
            updated_shadow_files.push(format!("{sp}/{f}"));
        }
    }

    let (cache, reparsed, removed) = sync_vault_cache(vault_root, cfg, &scope_rel_paths)?;
    total_reparsed += reparsed.len();
    total_removed += removed.len();

    let files_to_link: BTreeSet<String> = if target.is_none() {
        cache.files.keys().cloned().collect()
    } else if let Some(ref prefix) = scope_prefix {
        cache
            .files
            .keys()
            .filter(|k| prefix.is_empty() || *k == prefix || k.starts_with(&format!("{prefix}/")))
            .cloned()
            .collect()
    } else {
        scope_rel_paths
    };

    let corpus = CorpusIndex::build(&cache.files);
    let emb_ctx = if cfg.embeddings && !files_to_link.is_empty() {
        let spec = ModelSpec::from_name(&cfg.embedding_model)?;
        let ec = ensure_section_embeddings(vault_root, &cache.files, spec)?;
        Some((ec, spec))
    } else {
        None
    };

    // Pass 1: Compute outgoing shadow links for scoped files (and load existing for 2-hop topology)
    let mut computed_shadows: BTreeMap<String, FileShadow> = BTreeMap::new();
    for rel_path in &files_to_link {
        if let Some(parsed) = cache.files.get(rel_path) {
            let fshadow = if let Some((ref ec, spec)) = emb_ctx {
                let hybrid = HybridLinker {
                    embeddings: ec,
                    spec,
                };
                hybrid.compute_file_shadow(parsed, &corpus, cfg)
            } else {
                LexicalLinker.compute_file_shadow(parsed, &corpus, cfg)
            };
            computed_shadows.insert(rel_path.clone(), fshadow);
        }
    }

    // Scoped updates need incoming links from outside the scope as well.
    if !computed_shadows.is_empty() && cache.files.len() >= 4 {
        load_unscoped_shadows(vault_root, &cache, &files_to_link, &mut computed_shadows)?;
        add_adamic_adar_predictions(&mut computed_shadows, &cache, &files_to_link, cfg);
    }

    // Group affected files by their owning folder (outgoing ownership)
    let mut folders_to_touch: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rel_path in &files_to_link {
        let (folder, _) = split_folder_and_name(rel_path);
        folders_to_touch
            .entry(folder.to_string())
            .or_default()
            .push(rel_path.clone());
    }
    for rem in &removed {
        let (folder, _) = split_folder_and_name(rem);
        // Only touch folders not owned by a sub-project (sub-project shadows were already pruned)
        if !subprojects
            .iter()
            .any(|sp| path_is_in_subproject(folder, sp))
        {
            folders_to_touch.entry(folder.to_string()).or_default();
        }
    }

    for (folder, rel_paths) in folders_to_touch {
        let mut folder_shadow = load_folder_shadow(vault_root, &folder)?;

        for rem in &removed {
            let (rem_folder, rem_name) = split_folder_and_name(rem);
            if rem_folder == folder {
                folder_shadow.files.remove(rem_name);
            }
        }

        for rel_path in rel_paths {
            if let Some(file_shadow) = computed_shadows.remove(&rel_path) {
                let (_, file_name) = split_folder_and_name(&rel_path);
                for sec in file_shadow.sections.values() {
                    total_links_written += sec.links.len();
                }
                folder_shadow
                    .files
                    .insert(file_name.to_string(), file_shadow);
            }
        }

        save_folder_shadow(vault_root, &folder, &folder_shadow)?;
        let display_folder = if folder.is_empty() {
            ".shadow-md/_root.json".to_string()
        } else {
            format!(".shadow-md/{folder}.json")
        };
        updated_shadow_files.push(display_folder);
    }

    // Cross-project linking pass (only when sub-projects exist and cross-linking is enabled in config)
    if !subprojects.is_empty() && cfg.has_any_cross_project_linking() {
        let (cross_shadow, cross_links) =
            compute_cross_project_shadows(vault_root, cfg, &subprojects)?;
        save_cross_shadow(vault_root, &cross_shadow)?;
        if !cross_shadow.files.is_empty() {
            updated_shadow_files.push(".shadow-md/_cross.json".to_string());
            total_links_written += cross_links;
        }
    } else {
        save_cross_shadow(vault_root, &CrossProjectShadow::default())?;
    }

    Ok(UpdateReport {
        reparsed_files: total_reparsed,
        updated_shadow_files,
        removed_files: total_removed,
        total_shadow_links_written: total_links_written,
        discovered_subprojects: subprojects,
    })
}

pub fn load_or_build_cache(vault_root: &Path, cfg: &Config) -> Result<VaultCache> {
    let empty = BTreeSet::new();
    let (cache, _, _) = sync_vault_cache(vault_root, cfg, &empty)?;
    Ok(cache)
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            if current.len() >= 2 && !is_stopword(&current) {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= 2 && !is_stopword(&current) {
        tokens.push(current);
    }
    tokens
}

pub fn tokenize_stemmed(text: &str) -> Vec<String> {
    tokenize(text).into_iter().map(|t| stem_token(&t)).collect()
}

/// Lightweight rule-based stemmer for English + Polish inflections (zero dependencies).
/// Short words/acronyms (<5 chars) are preserved verbatim.
pub fn stem_token(word: &str) -> String {
    let char_len = word.chars().count();
    if char_len < 5 {
        return word.to_string();
    }

    // Longer multi-char suffixes first (Polish & English)
    const SUFFIXES: &[&str] = &[
        "ościach", "ościami", "ations", "ation", "ments", "ności", "owych", "owymi", "owego",
        "ością", "ment", "ness", "ings", "ości", "owej", "aniu", "enia", "enie", "ach", "ami",
        "owi", "ych", "ich", "ing", "ies", "ied", "ers", "ów", "om", "em", "ie", "ej", "ym", "im",
        "ed", "es", "ą", "ę", "y", "i", "a", "e", "u", "o", "s",
    ];

    for suf in SUFFIXES {
        if let Some(stem) = word.strip_suffix(suf)
            && stem.chars().count() >= 4
        {
            return stem.to_string();
        }
    }
    word.to_string()
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        // English
        "the" | "and" | "for" | "that" | "this" | "with" | "from" | "are" | "was" | "were"
            | "have" | "has" | "had" | "not" | "but" | "you" | "your" | "can" | "will" | "all"
            | "one" | "our" | "out" | "use" | "using" | "into" | "when" | "where" | "what"
            | "how" | "why" | "who" | "which" | "their" | "they" | "them" | "then" | "than"
            | "also" | "more" | "some" | "such" | "only" | "over" | "each" | "other" | "about"
            | "should" | "would" | "could" | "been" | "being" | "does" | "done" | "make"
            | "like" | "just" | "very" | "here" | "there" | "these" | "those" | "its"
            // Polish common function words
            | "oraz" | "jest" | "jako" | "przez" | "który" | "która" | "które" | "których"
            | "którzy" | "będzie" | "może" | "można" | "tylko" | "także" | "bardzo" | "tego"
            | "tej" | "tym" | "tych" | "albo" | "więc" | "jeśli" | "żeby" | "ponieważ"
            | "przed" | "między" | "gdzie" | "kiedy" | "wszystko" | "siebie" | "sobie"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_index_preserves_titles_tags_and_semantic_only_targets() {
        let mut files = BTreeMap::new();
        for path in ["quartz.md", "falcon.md", "lemon.md"] {
            let mut file = crate::parser::parse_markdown_str(path, "unrelated", 0, 9);
            if path == "falcon.md" {
                file.sections[0].tags.push("rare".into());
            }
            files.insert(path.to_string(), file);
        }
        let corpus = CorpusIndex::build(&files);
        let terms = HashMap::from([("quartz", 1.0)]);
        let bigrams = HashSet::new();
        let tags = HashSet::from(["rare"]);
        let hits = corpus.candidates(&terms, &bigrams, &tags, false);
        let mut paths: Vec<_> = hits
            .keys()
            .map(|&i| corpus.docs[i].rel_path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, ["falcon.md", "quartz.md"]);
        let semantic = corpus.candidates(&terms, &bigrams, &tags, true);
        assert_eq!(semantic.len(), corpus.docs.len());
    }

    #[test]
    fn word_boundary_query_does_not_match_substring_ast_in_elastycznosc() {
        let mut files = BTreeMap::new();
        files.insert(
            "doktryna.md".to_string(),
            crate::parser::parse_markdown_str(
                "doktryna.md",
                "# Elastyczność\n\nSzybka adaptacja.",
                0,
                30,
            ),
        );
        files.insert(
            "rag.md".to_string(),
            crate::parser::parse_markdown_str(
                "rag.md",
                "# AST Aware\n\nCodebase AST parsing.",
                0,
                35,
            ),
        );
        let corpus = CorpusIndex::build(&files);
        let hits = corpus.score_query("AST codebase");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "rag.md#ast-aware");
    }

    #[test]
    fn polish_inflections_stem_together() {
        assert_eq!(stem_token("władza"), stem_token("władzy"));
        assert_eq!(stem_token("władzę"), stem_token("władzą"));
        assert_eq!(stem_token("społecznej"), stem_token("społecznych"));
    }
}
