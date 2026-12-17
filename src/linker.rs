use crate::config::Config;
use crate::parser::{ParsedFile, ParsedSection};
use crate::storage::{
    load_folder_shadow, save_folder_shadow, split_folder_and_name, sync_vault_cache, FileShadow,
    SectionShadow, ShadowLink, VaultCache,
};
use anyhow::{bail, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Pluggable linking strategy interface (Strategy A: Lexical, Strategy C: Hybrid Embeddings)
pub trait Linker {
    fn name(&self) -> &'static str;
    fn compute_file_shadow(
        &self,
        source: &ParsedFile,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> FileShadow;
}

/// Lightweight in-memory BM25 / TF-IDF corpus index built from parsed vault sections.
pub struct CorpusIndex {
    pub docs: Vec<IndexedSection>,
    pub idf: HashMap<String, f64>,
    pub avg_doc_len: f64,
}

pub struct IndexedSection {
    pub rel_path: String,
    pub folder: String,
    pub node_id: String,
    pub file_title: String,
    pub section_title: String,
    pub anchor: String,
    pub tf: HashMap<String, usize>,
    pub len: usize,
    pub tags: HashSet<String>,
}

impl CorpusIndex {
    pub fn build(files: &BTreeMap<String, ParsedFile>) -> Self {
        let mut docs = Vec::new();
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut total_len: usize = 0;

        for file in files.values() {
            let (folder, _) = split_folder_and_name(&file.rel_path);
            for sec in &file.sections {
                let tokens = tokenize(&sec.text);
                let len = tokens.len();
                total_len += len;

                let mut tf: HashMap<String, usize> = HashMap::new();
                for tok in tokens {
                    *tf.entry(tok).or_insert(0) += 1;
                }
                for term in tf.keys() {
                    *df.entry(term.clone()).or_insert(0) += 1;
                }

                docs.push(IndexedSection {
                    rel_path: file.rel_path.clone(),
                    folder: folder.to_string(),
                    node_id: ParsedFile::node_id(&file.rel_path, &sec.anchor),
                    file_title: file.title.clone(),
                    section_title: sec.title.clone(),
                    anchor: sec.anchor.clone(),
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
        Self {
            docs,
            idf,
            avg_doc_len,
        }
    }

    /// Score a free-text query against every indexed section using BM25 + title/heading boost.
    pub fn score_query(&self, query: &str) -> Vec<(String, f64, Vec<String>)> {
        let q_tokens = tokenize(query);
        if q_tokens.is_empty() {
            return Vec::new();
        }
        let q_set: HashSet<&str> = q_tokens.iter().map(|s| s.as_str()).collect();
        let k1 = 1.5;
        let b = 0.75;

        let mut results = Vec::new();
        for doc in &self.docs {
            let mut score = 0.0;
            let mut matched = Vec::new();
            let title_lower = doc.section_title.to_lowercase();
            let file_title_lower = doc.file_title.to_lowercase();

            for &term in &q_set {
                let idf = self.idf.get(term).copied().unwrap_or(0.5);
                if let Some(&freq) = doc.tf.get(term) {
                    let f = freq as f64;
                    let denom = f + k1 * (1.0 - b + b * (doc.len as f64 / self.avg_doc_len));
                    score += idf * (f * (k1 + 1.0)) / denom;
                    matched.push(term.to_string());
                }
                if title_lower.contains(term) {
                    score += idf * 1.4;
                } else if file_title_lower.contains(term) {
                    score += idf * 0.7;
                }
            }

            if score > 0.0 {
                matched.sort();
                matched.dedup();
                results.push((doc.node_id.clone(), score, matched));
            }
        }

        results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        results
    }
}

/// Strategy A: Zero-ML Lexical + Structural Linker
pub struct LexicalLinker;

impl Linker for LexicalLinker {
    fn name(&self) -> &'static str {
        "lexical"
    }

    fn compute_file_shadow(
        &self,
        source: &ParsedFile,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> FileShadow {
        let (src_folder, _) = split_folder_and_name(&source.rel_path);
        let mut sections_map = BTreeMap::new();

        for sec in &source.sections {
            let links = self.score_section(source, src_folder, sec, corpus, cfg);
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
}

impl LexicalLinker {
    fn score_section(
        &self,
        source: &ParsedFile,
        src_folder: &str,
        sec: &ParsedSection,
        corpus: &CorpusIndex,
        cfg: &Config,
    ) -> Vec<ShadowLink> {
        let src_tokens = tokenize(&sec.text);
        if src_tokens.is_empty() && sec.tags.is_empty() {
            return Vec::new();
        }

        let mut src_tf: HashMap<String, usize> = HashMap::new();
        for tok in src_tokens {
            *src_tf.entry(tok).or_insert(0) += 1;
        }
        let src_text_lower = sec.text.to_lowercase();
        let src_tags: HashSet<&str> = sec.tags.iter().map(|s| s.as_str()).collect();

        // Compute TF-IDF norm for source
        let mut src_vec: HashMap<&str, f64> = HashMap::new();
        let mut src_norm_sq = 0.0;
        for (term, &freq) in &src_tf {
            let idf = corpus.idf.get(term).copied().unwrap_or(0.0);
            if idf <= 0.0 {
                continue;
            }
            let w = (1.0 + (freq as f64).ln()) * idf;
            src_vec.insert(term.as_str(), w);
            src_norm_sq += w * w;
        }
        let src_norm = src_norm_sq.sqrt();

        let mut candidates: Vec<ShadowLink> = Vec::new();

        for target in &corpus.docs {
            // Skip same-file sections (already structurally connected)
            if target.rel_path == source.rel_path {
                continue;
            }

            // 1. TF-IDF cosine similarity
            let mut dot = 0.0;
            let mut tgt_norm_sq = 0.0;
            let mut shared_terms: Vec<(&str, f64)> = Vec::new();

            for (term, &freq) in &target.tf {
                let idf = corpus.idf.get(term).copied().unwrap_or(0.0);
                if idf <= 0.0 {
                    continue;
                }
                let tw = (1.0 + (freq as f64).ln()) * idf;
                tgt_norm_sq += tw * tw;
                if let Some(&sw) = src_vec.get(term.as_str()) {
                    let contrib = sw * tw;
                    dot += contrib;
                    shared_terms.push((term.as_str(), contrib));
                }
            }

            let cosine = if src_norm > 0.0 && tgt_norm_sq > 0.0 {
                dot / (src_norm * tgt_norm_sq.sqrt())
            } else {
                0.0
            };

            // 2. Unlinked title/heading mention boost
            let mut mention_boost = 0.0;
            let mut mentioned_label: Option<&str> = None;
            if target.section_title.len() >= 4
                && src_text_lower.contains(&target.section_title.to_lowercase())
            {
                mention_boost = 0.35;
                mentioned_label = Some(&target.section_title);
            } else if target.file_title.len() >= 4
                && target.anchor.is_empty()
                && src_text_lower.contains(&target.file_title.to_lowercase())
            {
                mention_boost = 0.30;
                mentioned_label = Some(&target.file_title);
            }

            // 3. Shared tags boost
            let shared_tags: Vec<&str> = target
                .tags
                .iter()
                .filter(|t| src_tags.contains(t.as_str()))
                .map(|s| s.as_str())
                .collect();
            let tag_boost = (shared_tags.len() as f64 * 0.12).min(0.30);

            let mut raw_score = cosine + mention_boost + tag_boost;
            if raw_score <= 0.0 {
                continue;
            }

            // 4. Cross-folder bridge bonus
            let cross_folder = target.folder != src_folder;
            if cross_folder {
                raw_score *= cfg.cross_folder_bonus;
            }

            let final_score = (raw_score.min(1.0) * 1000.0).round() / 1000.0;
            if final_score < cfg.min_link_score {
                continue;
            }

            // Build concise provenance reason
            shared_terms.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let top_terms: Vec<&str> = shared_terms.iter().take(3).map(|(t, _)| *t).collect();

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
            let reason = if reason_parts.is_empty() {
                "lexical overlap".to_string()
            } else {
                reason_parts.join("; ")
            };

            candidates.push(ShadowLink {
                to: target.node_id.clone(),
                score: final_score,
                strategy: self.name().to_string(),
                reason,
            });
        }

        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.to.cmp(&b.to))
        });
        candidates.truncate(cfg.max_links_per_section);
        candidates
    }
}

#[derive(Debug, Clone)]
pub struct UpdateReport {
    pub reparsed_files: usize,
    pub updated_shadow_files: Vec<String>,
    pub removed_files: usize,
    pub total_shadow_links_written: usize,
}

/// Run an incremental or full update on `target_path` (None = whole vault, Some = file or folder).
pub fn run_update(
    vault_root: &Path,
    cfg: &Config,
    target: Option<&Path>,
) -> Result<UpdateReport> {
    if cfg.embeddings && !cfg!(feature = "embeddings") {
        bail!(
            "embeddings = true is set, but this binary was built without `--features embeddings`. \
             Run with Strategy A (lexical) or rebuild with `--features embeddings`."
        );
    }

    // Determine which relative paths are in scope for forced update
    let mut scope_rel_paths = BTreeSet::new();
    let mut scope_prefix: Option<String> = None;

    if let Some(t) = target {
        let abs = if t.is_absolute() {
            t.to_path_buf()
        } else {
            vault_root.join(t)
        };
        if !abs.exists() {
            bail!("target path does not exist: {}", abs.display());
        }
        let rel = crate::parser::normalize_rel_path(vault_root, &abs)?;
        if abs.is_file() {
            scope_rel_paths.insert(rel);
        } else {
            scope_prefix = Some(rel);
        }
    }

    let (cache, reparsed, removed) = sync_vault_cache(vault_root, cfg, &scope_rel_paths)?;

    // Determine which files need their outgoing shadow links recomputed
    let files_to_link: BTreeSet<String> = if target.is_none() {
        cache.files.keys().cloned().collect()
    } else if let Some(ref prefix) = scope_prefix {
        cache
            .files
            .keys()
            .filter(|k| {
                prefix.is_empty()
                    || *k == prefix
                    || k.starts_with(&format!("{prefix}/"))
            })
            .cloned()
            .collect()
    } else {
        scope_rel_paths
    };

    let corpus = CorpusIndex::build(&cache.files);
    let linker = LexicalLinker;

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
        folders_to_touch.entry(folder.to_string()).or_default();
    }

    let mut updated_shadow_files = Vec::new();
    let mut total_links_written = 0;

    for (folder, rel_paths) in folders_to_touch {
        let mut folder_shadow = load_folder_shadow(vault_root, &folder)?;

        // Remove entries for deleted files in this folder
        for rem in &removed {
            let (rem_folder, rem_name) = split_folder_and_name(rem);
            if rem_folder == folder {
                folder_shadow.files.remove(rem_name);
            }
        }

        // Update outgoing links for each scoped file in this folder
        for rel_path in rel_paths {
            if let Some(parsed) = cache.files.get(&rel_path) {
                let (_, file_name) = split_folder_and_name(&rel_path);
                let file_shadow = linker.compute_file_shadow(parsed, &corpus, cfg);
                for sec in file_shadow.sections.values() {
                    total_links_written += sec.links.len();
                }
                folder_shadow.files.insert(file_name.to_string(), file_shadow);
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

    Ok(UpdateReport {
        reparsed_files: reparsed.len(),
        updated_shadow_files,
        removed_files: removed.len(),
        total_shadow_links_written: total_links_written,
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

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "the" | "and" | "for" | "that" | "this" | "with" | "from" | "are" | "was" | "were"
            | "have" | "has" | "had" | "not" | "but" | "you" | "your" | "can" | "will" | "all"
            | "one" | "our" | "out" | "use" | "using" | "into" | "when" | "where" | "what"
            | "how" | "why" | "who" | "which" | "their" | "they" | "them" | "then" | "than"
            | "also" | "more" | "some" | "such" | "only" | "over" | "each" | "other" | "about"
            | "should" | "would" | "could" | "been" | "being" | "does" | "done" | "make"
            | "like" | "just" | "very" | "here" | "there" | "these" | "those" | "its"
    )
}
