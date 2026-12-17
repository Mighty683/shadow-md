use crate::config::Config;
use crate::linker::{load_or_build_cache, tokenize_stemmed, CorpusIndex};
use crate::parser::{extract_line_slice, slugify, ExplicitLinkKind, ParsedFile};
use crate::storage::{
    discover_subprojects, load_all_folder_shadows, load_cross_shadow, path_is_in_subproject,
    split_folder_and_name, FileShadow,
};
use anyhow::{bail, Result};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Section,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Structural,
    Explicit,
    Shadow,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphNode {
    pub id: String,
    pub rel_path: String,
    pub anchor: String,
    pub folder: String,
    pub title: String,
    pub kind: NodeKind,
    pub level: u8,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedLink {
    pub from: String,
    pub raw_target: String,
    pub kind: ExplicitLinkKind,
    pub suggestion: Option<String>,
}

pub struct KnowledgeGraph {
    pub nodes: BTreeMap<String, GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub outgoing: HashMap<String, Vec<usize>>,
    pub incoming: HashMap<String, Vec<usize>>,
    pub files: BTreeMap<String, ParsedFile>,
    pub subprojects: Vec<String>,
    pub unresolved_links: Vec<UnresolvedLink>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocateHit {
    pub node_id: String,
    pub rel_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub title: String,
    pub score: f64,
    pub provenance: String,
    pub matched_terms: Vec<String>,
    pub connected_via: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedRef {
    pub node_id: String,
    pub direction: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextItem {
    pub node_id: String,
    pub rel_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub title: String,
    pub score: f64,
    pub provenance: String,
    pub content: String,
    pub truncated: bool,
    pub related: Vec<RelatedRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextBundle {
    pub query: String,
    pub budget_chars: usize,
    pub used_chars: usize,
    pub items: Vec<ContextItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnlinkedBridge {
    pub from: String,
    pub to: String,
    pub score: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub total_files: usize,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub broken_links: Vec<UnresolvedLink>,
    pub stale_shadow_links: Vec<GraphEdge>,
    pub orphan_files: Vec<String>,
    pub unlinked_bridges: Vec<UnlinkedBridge>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathStep {
    pub from: String,
    pub to: String,
    pub direction: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathResult {
    pub from: String,
    pub to: String,
    pub found: bool,
    pub hops: usize,
    pub total_cost: f64,
    pub steps: Vec<PathStep>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NeighborView {
    pub target: String,
    pub outgoing: Vec<GraphEdge>,
    pub incoming: Vec<GraphEdge>,
}

impl KnowledgeGraph {
    /// Build the unified in-memory graph by merging:
    /// 1. Structural edges (folder + file/heading hierarchy)
    /// 2. Explicit user links parsed from `.md`
    /// 3. Shadow links loaded from `.shadow-md/**/*.json` (including nested sub-projects and `_cross.json`)
    pub fn build(vault_root: &Path, cfg: &Config) -> Result<Self> {
        let (all_files, all_shadows, all_subprojects) = load_aggregated_vault(vault_root, cfg)?;

        let mut nodes: BTreeMap<String, GraphNode> = BTreeMap::new();
        let mut edges: Vec<GraphEdge> = Vec::new();

        // Lookup indices for resolving wikilinks / markdown links
        let mut stem_to_path: HashMap<String, String> = HashMap::new();
        let mut title_to_path: HashMap<String, String> = HashMap::new();
        let mut alias_to_path: HashMap<String, String> = HashMap::new();
        let mut folder_files: HashMap<String, Vec<String>> = HashMap::new();

        // 1. Register file + section nodes and structural containment edges
        for (rel_path, file) in &all_files {
            let (folder, file_name) = split_folder_and_name(rel_path);
            let stem = Path::new(file_name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            stem_to_path.entry(stem).or_insert_with(|| rel_path.clone());
            title_to_path
                .entry(file.title.to_lowercase())
                .or_insert_with(|| rel_path.clone());
            for alias in &file.aliases {
                alias_to_path
                    .entry(alias.to_lowercase())
                    .or_insert_with(|| rel_path.clone());
            }
            folder_files
                .entry(folder.to_string())
                .or_default()
                .push(rel_path.clone());

            let file_end_line = file
                .sections
                .iter()
                .map(|s| s.end_line)
                .max()
                .unwrap_or(1)
                .max(1);
            nodes.insert(
                rel_path.clone(),
                GraphNode {
                    id: rel_path.clone(),
                    rel_path: rel_path.clone(),
                    anchor: String::new(),
                    folder: folder.to_string(),
                    title: file.title.clone(),
                    kind: NodeKind::File,
                    level: 0,
                    start_line: 1,
                    end_line: file_end_line,
                },
            );

            for sec in &file.sections {
                if sec.anchor.is_empty() {
                    continue;
                }
                let node_id = ParsedFile::node_id(rel_path, &sec.anchor);
                nodes.insert(
                    node_id.clone(),
                    GraphNode {
                        id: node_id.clone(),
                        rel_path: rel_path.clone(),
                        anchor: sec.anchor.clone(),
                        folder: folder.to_string(),
                        title: sec.title.clone(),
                        kind: NodeKind::Section,
                        level: sec.level,
                        start_line: sec.start_line,
                        end_line: sec.end_line,
                    },
                );

                let parent_id = match &sec.parent_anchor {
                    Some(pa) => ParsedFile::node_id(rel_path, pa),
                    None => rel_path.clone(),
                };
                edges.push(GraphEdge {
                    from: parent_id,
                    to: node_id,
                    kind: EdgeKind::Structural,
                    weight: 0.40,
                    reason: "heading hierarchy".to_string(),
                    stale: false,
                });
            }
        }

        // Light structural edges between sibling files in the same folder (chained via hub/README or first file)
        for (folder, mut fpaths) in folder_files {
            if fpaths.len() < 2 {
                continue;
            }
            fpaths.sort();
            let hub = fpaths
                .iter()
                .find(|p| {
                    let lower = p.to_lowercase();
                    lower.ends_with("readme.md") || lower.ends_with("index.md")
                })
                .cloned()
                .unwrap_or_else(|| fpaths[0].clone());

            let label = if folder.is_empty() {
                "vault root sibling".to_string()
            } else {
                format!("folder sibling ({folder})")
            };
            for fp in &fpaths {
                if *fp != hub {
                    edges.push(GraphEdge {
                        from: hub.clone(),
                        to: fp.clone(),
                        kind: EdgeKind::Structural,
                        weight: 0.20,
                        reason: label.clone(),
                        stale: false,
                    });
                }
            }
        }

        // 2. Explicit user links parsed from .md files (also record unresolved links for `doctor`)
        let mut unresolved_links: Vec<UnresolvedLink> = Vec::new();
        for (rel_path, file) in &all_files {
            let (src_folder, _) = split_folder_and_name(rel_path);
            for sec in &file.sections {
                let from_id = ParsedFile::node_id(rel_path, &sec.anchor);
                for link in &sec.explicit_links {
                    if let Some(resolved) = resolve_explicit_link(
                        src_folder,
                        rel_path,
                        &link.raw_target,
                        &link.kind,
                        &nodes,
                        &stem_to_path,
                        &title_to_path,
                        &alias_to_path,
                    ) {
                        if resolved != from_id {
                            edges.push(GraphEdge {
                                from: from_id.clone(),
                                to: resolved,
                                kind: EdgeKind::Explicit,
                                weight: 1.0,
                                reason: format!("explicit link ({})", link.raw_target),
                                stale: false,
                            });
                        }
                    } else {
                        let suggestion = suggest_broken_link_target(
                            &link.raw_target,
                            &stem_to_path,
                            &title_to_path,
                            &alias_to_path,
                        );
                        unresolved_links.push(UnresolvedLink {
                            from: from_id.clone(),
                            raw_target: link.raw_target.clone(),
                            kind: link.kind.clone(),
                            suggestion,
                        });
                    }
                }
            }
        }

        // 3. Shadow links loaded from mirrored .shadow-md/**/*.json, nested sub-projects, and _cross.json
        for (rel_path, file_shadow) in all_shadows {
            let current_file = all_files.get(&rel_path);
            for (anchor, sec_shadow) in file_shadow.sections {
                let from_id = ParsedFile::node_id(&rel_path, &anchor);
                let src_drifted = match current_file {
                    None => true,
                    Some(pf) => pf
                        .sections
                        .iter()
                        .find(|s| s.anchor == anchor)
                        .map(|s| s.hash != sec_shadow.hash)
                        .unwrap_or(true),
                };

                for slink in sec_shadow.links {
                    let target_missing = !nodes.contains_key(&slink.to);
                    let stale = src_drifted || target_missing;
                    edges.push(GraphEdge {
                        from: from_id.clone(),
                        to: slink.to,
                        kind: EdgeKind::Shadow,
                        weight: (slink.score * 0.75).max(0.05),
                        reason: slink.reason,
                        stale,
                    });
                }
            }
        }

        let mut outgoing: HashMap<String, Vec<usize>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, edge) in edges.iter().enumerate() {
            outgoing.entry(edge.from.clone()).or_default().push(idx);
            incoming.entry(edge.to.clone()).or_default().push(idx);
        }

        Ok(Self {
            nodes,
            edges,
            outgoing,
            incoming,
            files: all_files,
            subprojects: all_subprojects,
            unresolved_links,
        })
    }

    /// Run Personalized PageRank over the unified graph (bidirectional weighted transitions).
    pub fn personalized_pagerank(
        &self,
        seeds: &HashMap<String, f64>,
        iterations: usize,
        damping: f64,
    ) -> HashMap<String, f64> {
        let node_ids: Vec<&String> = self.nodes.keys().collect();
        let n = node_ids.len();
        if n == 0 {
            return HashMap::new();
        }

        // Normalize teleport vector
        let mut teleport: HashMap<&str, f64> = HashMap::new();
        let seed_sum: f64 = seeds.values().copied().sum();
        if seed_sum > 0.0 {
            for (k, &v) in seeds {
                if self.nodes.contains_key(k) {
                    teleport.insert(k.as_str(), v / seed_sum);
                }
            }
        } else {
            let uniform = 1.0 / n as f64;
            for id in &node_ids {
                teleport.insert(id.as_str(), uniform);
            }
        }

        // Build bidirectional weighted adjacency list (skip stale edges for ranking)
        let mut adj: HashMap<&str, Vec<(&str, f64)>> = HashMap::new();
        for edge in &self.edges {
            if edge.stale {
                continue;
            }
            if !self.nodes.contains_key(&edge.from) || !self.nodes.contains_key(&edge.to) {
                continue;
            }
            adj.entry(edge.from.as_str())
                .or_default()
                .push((edge.to.as_str(), edge.weight));
            // Reverse edge (backlink propagation) at slightly lower weight
            adj.entry(edge.to.as_str())
                .or_default()
                .push((edge.from.as_str(), edge.weight * 0.85));
        }

        let mut rank: HashMap<&str, f64> = node_ids
            .iter()
            .map(|id| (id.as_str(), teleport.get(id.as_str()).copied().unwrap_or(0.0)))
            .collect();

        for _ in 0..iterations {
            let mut next: HashMap<&str, f64> = node_ids
                .iter()
                .map(|id| {
                    let tp = teleport.get(id.as_str()).copied().unwrap_or(0.0);
                    (id.as_str(), (1.0 - damping) * tp)
                })
                .collect();

            for &u in &node_ids {
                let r_u = rank.get(u.as_str()).copied().unwrap_or(0.0);
                if r_u <= 0.0 {
                    continue;
                }
                if let Some(nbrs) = adj.get(u.as_str()) {
                    let w_sum: f64 = nbrs.iter().map(|(_, w)| *w).sum();
                    if w_sum > 0.0 {
                        for &(v, w) in nbrs {
                            *next.entry(v).or_insert(0.0) += damping * r_u * (w / w_sum);
                        }
                    }
                } else {
                    // Dangling node: distribute to teleport
                    for (&t_node, &tp) in &teleport {
                        *next.entry(t_node).or_insert(0.0) += damping * r_u * tp;
                    }
                }
            }
            rank = next;
        }

        rank.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    /// Standalone question locator: BM25 seed scoring + Personalized PageRank diffusion.
    pub fn locate(&self, query: &str, top_k: usize) -> Vec<LocateHit> {
        let corpus = CorpusIndex::build(&self.files);
        let raw_hits = corpus.score_query(query);
        if raw_hits.is_empty() {
            return Vec::new();
        }

        let mut seeds: HashMap<String, f64> = HashMap::new();
        let mut matched_map: HashMap<String, Vec<String>> = HashMap::new();
        let max_bm25 = raw_hits[0].1.max(1e-9);

        for (node_id, score, terms) in raw_hits.iter().take(12) {
            seeds.insert(node_id.clone(), *score / max_bm25);
            matched_map.insert(node_id.clone(), terms.clone());
        }

        let ppr = self.personalized_pagerank(&seeds, 25, 0.85);
        let seed_set: HashSet<&String> = seeds.keys().collect();

        let mut combined: Vec<LocateHit> = ppr
            .into_iter()
            .filter_map(|(node_id, pr_score)| {
                let node = self.nodes.get(&node_id)?;
                let direct = seeds.get(&node_id).copied().unwrap_or(0.0);
                let final_score = pr_score * 0.65 + direct * 0.35;
                if final_score <= 0.001 {
                    return None;
                }

                let provenance = if direct > 0.0 {
                    "direct_match".to_string()
                } else {
                    "graph_connected".to_string()
                };

                // Explain connections to seed nodes
                let mut connected_via = Vec::new();
                if let Some(in_edges) = self.incoming.get(&node_id) {
                    for &idx in in_edges {
                        let e = &self.edges[idx];
                        if !e.stale && seed_set.contains(&e.from) {
                            connected_via.push(format!("<- {} ({:?})", e.from, e.kind));
                        }
                    }
                }
                if let Some(out_edges) = self.outgoing.get(&node_id) {
                    for &idx in out_edges {
                        let e = &self.edges[idx];
                        if !e.stale && seed_set.contains(&e.to) {
                            connected_via.push(format!("-> {} ({:?})", e.to, e.kind));
                        }
                    }
                }
                connected_via.truncate(3);

                Some(LocateHit {
                    node_id: node_id.clone(),
                    rel_path: node.rel_path.clone(),
                    start_line: node.start_line,
                    end_line: node.end_line,
                    title: node.title.clone(),
                    score: (final_score * 10000.0).round() / 10000.0,
                    provenance,
                    matched_terms: matched_map.get(&node_id).cloned().unwrap_or_default(),
                    connected_via,
                })
            })
            .collect();

        combined.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.node_id.cmp(&b.node_id))
        });
        combined.truncate(top_k);
        combined
    }

    /// Ripwire-style compact ranked map of the vault or a scoped subtree within a character budget.
    pub fn render_map(&self, scope: Option<&str>, budget_chars: usize) -> String {
        let mut seeds = HashMap::new();
        if let Some(sc) = scope {
            for id in self.nodes.keys() {
                if id == sc || id.starts_with(&format!("{sc}/")) || id.starts_with(&format!("{sc}#"))
                {
                    seeds.insert(id.clone(), 1.0);
                }
            }
        }
        let ranks = self.personalized_pagerank(&seeds, 20, 0.85);

        // Rank files by max rank across the file and its sections
        let mut file_ranks: Vec<(&String, f64)> = self
            .files
            .keys()
            .filter(|fp| match scope {
                None => true,
                Some(sc) => {
                    *fp == sc
                        || fp.starts_with(&format!("{sc}/"))
                        || sc.starts_with(&format!("{fp}#"))
                }
            })
            .map(|fp| {
                let mut best = ranks.get(fp).copied().unwrap_or(0.0);
                if let Some(pf) = self.files.get(fp) {
                    for sec in &pf.sections {
                        let nid = ParsedFile::node_id(fp, &sec.anchor);
                        best = best.max(ranks.get(&nid).copied().unwrap_or(0.0));
                    }
                }
                (fp, best)
            })
            .collect();

        file_ranks.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(b.0))
        });

        let mut out = String::new();
        let header = format!(
            "# shadow-md map (files: {}, nodes: {}, edges: {})\n\n",
            self.files.len(),
            self.nodes.len(),
            self.edges.len()
        );
        out.push_str(&header);

        for (fp, score) in file_ranks {
            let pf = &self.files[fp];
            let mut block = format!("## {} (rank: {:.4})\n", fp, score);
            for sec in &pf.sections {
                if !sec.anchor.is_empty() {
                    let indent = "  ".repeat(sec.level.saturating_sub(1) as usize);
                    let line_info = if sec.start_line > 0 {
                        format!(" [L{}-L{}]", sec.start_line, sec.end_line)
                    } else {
                        String::new()
                    };
                    block.push_str(&format!(
                        "{indent}- #{} ({}){line_info}\n",
                        sec.anchor, sec.title
                    ));
                }
                let nid = ParsedFile::node_id(fp, &sec.anchor);
                if let Some(out_idxs) = self.outgoing.get(&nid) {
                    for &idx in out_idxs {
                        let e = &self.edges[idx];
                        if e.kind == EdgeKind::Structural {
                            continue;
                        }
                        let tag = match (e.kind, e.stale) {
                            (EdgeKind::Explicit, _) => "explicit",
                            (EdgeKind::Shadow, true) => "shadow:STALE",
                            (EdgeKind::Shadow, false) => "shadow",
                            _ => "other",
                        };
                        block.push_str(&format!("    -> {} [{}]\n", e.to, tag));
                    }
                }
            }
            block.push('\n');

            if out.len() + block.len() > budget_chars {
                out.push_str("... [truncated to --budget]\n");
                break;
            }
            out.push_str(&block);
        }

        out
    }

    /// Return incoming and outgoing edges within `depth` hops of `target`.
    pub fn neighbors(&self, target: &str, depth: usize) -> Result<NeighborView> {
        if !self.nodes.contains_key(target) {
            bail!("node not found in graph: {target}");
        }

        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        visited.insert(target.to_string());
        queue.push_back((target.to_string(), 0));

        let mut out_edges = Vec::new();
        let mut in_edges = Vec::new();
        let mut seen_out = HashSet::new();
        let mut seen_in = HashSet::new();

        while let Some((curr, d)) = queue.pop_front() {
            if d >= depth {
                continue;
            }
            if let Some(idxs) = self.outgoing.get(&curr) {
                for &idx in idxs {
                    let e = &self.edges[idx];
                    if seen_out.insert(idx) {
                        out_edges.push(e.clone());
                    }
                    if visited.insert(e.to.clone()) {
                        queue.push_back((e.to.clone(), d + 1));
                    }
                }
            }
            if let Some(idxs) = self.incoming.get(&curr) {
                for &idx in idxs {
                    let e = &self.edges[idx];
                    if seen_in.insert(idx) {
                        in_edges.push(e.clone());
                    }
                    if visited.insert(e.from.clone()) {
                        queue.push_back((e.from.clone(), d + 1));
                    }
                }
            }
        }

        Ok(NeighborView {
            target: target.to_string(),
            outgoing: out_edges,
            incoming: in_edges,
        })
    }

    /// Pack the top matching sections and their 1-hop related pointers within a character budget.
    /// Reads source `.md` files strictly read-only to return exact Markdown slices.
    pub fn build_context(
        &self,
        vault_root: &Path,
        query: &str,
        top_k: usize,
        budget_chars: usize,
        max_neighbors: usize,
    ) -> ContextBundle {
        let hits = self.locate(query, top_k);
        let mut items = Vec::new();
        let mut used_chars = 0usize;
        let mut file_cache: HashMap<String, String> = HashMap::new();

        for hit in hits {
            let raw_slice = {
                let raw_file = file_cache
                    .entry(hit.rel_path.clone())
                    .or_insert_with(|| {
                        fs::read_to_string(vault_root.join(&hit.rel_path)).unwrap_or_default()
                    });
                if !raw_file.is_empty() && hit.start_line > 0 {
                    extract_line_slice(raw_file, hit.start_line, hit.end_line)
                } else {
                    self.files
                        .get(&hit.rel_path)
                        .and_then(|pf| {
                            pf.sections
                                .iter()
                                .find(|s| ParsedFile::node_id(&hit.rel_path, &s.anchor) == hit.node_id)
                                .map(|s| s.text.clone())
                        })
                        .unwrap_or_default()
                }
            };

            let mut related: Vec<RelatedRef> = Vec::new();
            if max_neighbors > 0 {
                let mut seen_peers = HashSet::new();
                if let Some(idxs) = self.outgoing.get(&hit.node_id) {
                    for &idx in idxs {
                        let e = &self.edges[idx];
                        if e.kind == EdgeKind::Structural || e.stale {
                            continue;
                        }
                        if seen_peers.insert(e.to.clone()) {
                            related.push(RelatedRef {
                                node_id: e.to.clone(),
                                direction: "->".to_string(),
                                kind: e.kind,
                                weight: e.weight,
                                reason: e.reason.clone(),
                            });
                        }
                    }
                }
                if let Some(idxs) = self.incoming.get(&hit.node_id) {
                    for &idx in idxs {
                        let e = &self.edges[idx];
                        if e.kind == EdgeKind::Structural || e.stale {
                            continue;
                        }
                        if seen_peers.insert(e.from.clone()) {
                            related.push(RelatedRef {
                                node_id: e.from.clone(),
                                direction: "<-".to_string(),
                                kind: e.kind,
                                weight: e.weight,
                                reason: e.reason.clone(),
                            });
                        }
                    }
                }
                related.sort_by(|a, b| {
                    b.weight
                        .partial_cmp(&a.weight)
                        .unwrap_or(Ordering::Equal)
                        .then_with(|| a.node_id.cmp(&b.node_id))
                });
                related.truncate(max_neighbors);
            }

            let header_overhead = hit.node_id.len() + 64 + related.len() * 48;
            let remaining = budget_chars.saturating_sub(used_chars + header_overhead);
            if !items.is_empty() && remaining < 120 {
                break;
            }

            let (content, truncated) = if raw_slice.len() <= remaining || budget_chars == 0 {
                (raw_slice, false)
            } else {
                let cut = floor_char_boundary(&raw_slice, remaining.max(80));
                (format!("{}\n... [truncated]", &raw_slice[..cut]), true)
            };

            used_chars += header_overhead + content.len();
            items.push(ContextItem {
                node_id: hit.node_id,
                rel_path: hit.rel_path,
                start_line: hit.start_line,
                end_line: hit.end_line,
                title: hit.title,
                score: hit.score,
                provenance: hit.provenance,
                content,
                truncated,
                related,
            });

            if used_chars >= budget_chars && budget_chars > 0 {
                break;
            }
        }

        ContextBundle {
            query: query.to_string(),
            budget_chars,
            used_chars,
            items,
        }
    }

    /// Render a `ContextBundle` as compact, agent- and human-friendly Markdown.
    pub fn render_context_bundle(bundle: &ContextBundle) -> String {
        if bundle.items.is_empty() {
            return format!("No matching context found for query: \"{}\"\n", bundle.query);
        }
        let mut out = format!(
            "# shadow-md context: \"{}\" (sections: {}, budget: {}/{} chars)\n\n",
            bundle.query,
            bundle.items.len(),
            bundle.used_chars,
            bundle.budget_chars
        );
        for (i, item) in bundle.items.iter().enumerate() {
            out.push_str(&format!(
                "## {}. {} (L{}-L{}) [score: {:.4}, {}]\n\n",
                i + 1,
                item.node_id,
                item.start_line,
                item.end_line,
                item.score,
                item.provenance
            ));
            out.push_str(item.content.trim_end());
            out.push_str("\n\n");
            if !item.related.is_empty() {
                out.push_str("Related:\n");
                for rel in &item.related {
                    let kind = match rel.kind {
                        EdgeKind::Explicit => "explicit",
                        EdgeKind::Shadow => "shadow",
                        EdgeKind::Structural => "structural",
                    };
                    out.push_str(&format!(
                        "- {} {} [{}, w={:.2}] ({})\n",
                        rel.direction, rel.node_id, kind, rel.weight, rel.reason
                    ));
                }
                out.push('\n');
            }
        }
        out
    }

    /// Inspect vault health without editing any `.md` files: broken links, stale shadows, orphans, and unlinked bridges.
    pub fn doctor(&self, bridge_threshold: f64) -> DoctorReport {
        let mut stale_shadow_links: Vec<GraphEdge> = self
            .edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Shadow && e.stale)
            .cloned()
            .collect();
        stale_shadow_links.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));

        // Track connected files (via any non-stale explicit or shadow edge) and explicit file pairs
        let mut connected_files: HashSet<&str> = HashSet::new();
        let mut explicit_file_pairs: HashSet<(&str, &str)> = HashSet::new();
        for e in &self.edges {
            if e.kind == EdgeKind::Structural || e.stale {
                continue;
            }
            let f_from = e.from.split('#').next().unwrap_or(&e.from);
            let f_to = e.to.split('#').next().unwrap_or(&e.to);
            if f_from != f_to {
                connected_files.insert(f_from);
                connected_files.insert(f_to);
                if e.kind == EdgeKind::Explicit {
                    let pair = if f_from < f_to {
                        (f_from, f_to)
                    } else {
                        (f_to, f_from)
                    };
                    explicit_file_pairs.insert(pair);
                }
            }
        }

        let mut orphan_files: Vec<String> = self
            .files
            .keys()
            .filter(|fp| !connected_files.contains(fp.as_str()))
            .cloned()
            .collect();
        orphan_files.sort();

        // Collect highest-confidence unlinked shadow bridges per undirected file pair
        let mut best_bridges: HashMap<(String, String), UnlinkedBridge> = HashMap::new();
        for e in &self.edges {
            if e.kind != EdgeKind::Shadow || e.stale {
                continue;
            }
            let raw_score = ((e.weight / 0.75).min(1.0) * 1000.0).round() / 1000.0;
            if raw_score < bridge_threshold {
                continue;
            }
            let f_from = e.from.split('#').next().unwrap_or(&e.from);
            let f_to = e.to.split('#').next().unwrap_or(&e.to);
            if f_from == f_to {
                continue;
            }
            let pair_ref = if f_from < f_to {
                (f_from, f_to)
            } else {
                (f_to, f_from)
            };
            if explicit_file_pairs.contains(&pair_ref) {
                continue;
            }
            let key = (pair_ref.0.to_string(), pair_ref.1.to_string());
            let candidate = UnlinkedBridge {
                from: e.from.clone(),
                to: e.to.clone(),
                score: raw_score,
                reason: e.reason.clone(),
            };
            match best_bridges.get(&key) {
                Some(prev) if prev.score >= candidate.score => {}
                _ => {
                    best_bridges.insert(key, candidate);
                }
            }
        }

        let mut unlinked_bridges: Vec<UnlinkedBridge> = best_bridges.into_values().collect();
        unlinked_bridges.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.from.cmp(&b.from))
                .then_with(|| a.to.cmp(&b.to))
        });

        let mut broken_links = self.unresolved_links.clone();
        broken_links.sort_by(|a, b| {
            a.from
                .cmp(&b.from)
                .then_with(|| a.raw_target.cmp(&b.raw_target))
        });

        DoctorReport {
            total_files: self.files.len(),
            total_nodes: self.nodes.len(),
            total_edges: self.edges.len(),
            broken_links,
            stale_shadow_links,
            orphan_files,
            unlinked_bridges,
        }
    }

    /// Resolve a user-supplied node reference (exact node ID, path, filename stem, title, or alias).
    pub fn resolve_node_ref(&self, query: &str) -> Result<String> {
        if self.nodes.contains_key(query) {
            return Ok(query.to_string());
        }
        let lower = query.trim().to_lowercase();
        // Exact case-insensitive node ID match
        if let Some(id) = self.nodes.keys().find(|k| k.to_lowercase() == lower) {
            return Ok(id.clone());
        }
        // Match by file stem, file title, or frontmatter alias
        let mut matches = Vec::new();
        for (rel_path, pf) in &self.files {
            let (_, fname) = split_folder_and_name(rel_path);
            let stem = Path::new(fname)
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if fname.to_lowercase() == lower
                || stem == lower
                || pf.title.to_lowercase() == lower
                || pf.aliases.iter().any(|a| a.to_lowercase() == lower)
            {
                matches.push(rel_path.clone());
            }
        }
        matches.sort();
        matches.dedup();
        match matches.len() {
            1 => Ok(matches.remove(0)),
            0 => bail!("node not found in graph: {query}"),
            _ => bail!(
                "ambiguous node reference '{query}'; matches: {}",
                matches.join(", ")
            ),
        }
    }

    /// Find the weighted shortest path between two nodes across explicit, shadow, and heading-hierarchy edges.
    pub fn shortest_path(
        &self,
        from_ref: &str,
        to_ref: &str,
        include_structural: bool,
    ) -> Result<PathResult> {
        let start = self.resolve_node_ref(from_ref)?;
        let goal = self.resolve_node_ref(to_ref)?;
        if start == goal {
            return Ok(PathResult {
                from: start,
                to: goal,
                found: true,
                hops: 0,
                total_cost: 0.0,
                steps: Vec::new(),
            });
        }

        // Build undirected adjacency list with cost = 1 / weight (intra-file heading hops cost 0.25)
        let mut adj: HashMap<&str, Vec<(&str, usize, bool, f64)>> = HashMap::new();
        for (idx, e) in self.edges.iter().enumerate() {
            if e.stale {
                continue;
            }
            if !self.nodes.contains_key(&e.from) || !self.nodes.contains_key(&e.to) {
                continue;
            }
            let cost = match e.kind {
                EdgeKind::Explicit => 1.0 / e.weight.max(0.05),
                EdgeKind::Shadow => 1.0 / e.weight.max(0.05),
                EdgeKind::Structural => {
                    if e.reason == "heading hierarchy" {
                        0.25
                    } else if include_structural {
                        5.0
                    } else {
                        continue;
                    }
                }
            };
            adj.entry(e.from.as_str())
                .or_default()
                .push((e.to.as_str(), idx, true, cost));
            adj.entry(e.to.as_str())
                .or_default()
                .push((e.from.as_str(), idx, false, cost));
        }

        #[derive(Clone, PartialEq)]
        struct State<'a> {
            cost: f64,
            node: &'a str,
        }
        impl Eq for State<'_> {}
        impl Ord for State<'_> {
            fn cmp(&self, other: &Self) -> Ordering {
                other
                    .cost
                    .total_cmp(&self.cost)
                    .then_with(|| other.node.cmp(self.node))
            }
        }
        impl PartialOrd for State<'_> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut dist: HashMap<&str, f64> = HashMap::new();
        let mut prev: HashMap<&str, (&str, usize, bool)> = HashMap::new();
        let mut heap = BinaryHeap::new();

        dist.insert(start.as_str(), 0.0);
        heap.push(State {
            cost: 0.0,
            node: start.as_str(),
        });

        while let Some(State { cost, node }) = heap.pop() {
            if node == goal.as_str() {
                break;
            }
            if cost > dist.get(node).copied().unwrap_or(f64::INFINITY) {
                continue;
            }
            if let Some(nbrs) = adj.get(node) {
                for &(next_node, edge_idx, forward, edge_cost) in nbrs {
                    let next_cost = cost + edge_cost;
                    if next_cost < dist.get(next_node).copied().unwrap_or(f64::INFINITY) {
                        dist.insert(next_node, next_cost);
                        prev.insert(next_node, (node, edge_idx, forward));
                        heap.push(State {
                            cost: next_cost,
                            node: next_node,
                        });
                    }
                }
            }
        }

        let Some(&total_cost) = dist.get(goal.as_str()) else {
            return Ok(PathResult {
                from: start,
                to: goal,
                found: false,
                hops: 0,
                total_cost: 0.0,
                steps: Vec::new(),
            });
        };

        let mut steps = Vec::new();
        let mut curr = goal.as_str();
        while let Some(&(parent, edge_idx, forward)) = prev.get(curr) {
            let e = &self.edges[edge_idx];
            steps.push(PathStep {
                from: parent.to_string(),
                to: curr.to_string(),
                direction: if forward {
                    "->".to_string()
                } else {
                    "<-".to_string()
                },
                kind: e.kind,
                weight: e.weight,
                reason: e.reason.clone(),
            });
            curr = parent;
        }
        steps.reverse();

        Ok(PathResult {
            from: start,
            to: goal,
            found: true,
            hops: steps.len(),
            total_cost: (total_cost * 1000.0).round() / 1000.0,
            steps,
        })
    }
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn suggest_broken_link_target(
    raw_target: &str,
    stem_to_path: &HashMap<String, String>,
    title_to_path: &HashMap<String, String>,
    alias_to_path: &HashMap<String, String>,
) -> Option<String> {
    let base = raw_target.split('#').next().unwrap_or(raw_target).trim();
    let q_tokens: HashSet<String> = tokenize_stemmed(base).into_iter().collect();
    if q_tokens.is_empty() {
        return None;
    }
    let mut best: Option<(f64, &str)> = None;
    let candidates = stem_to_path
        .iter()
        .chain(title_to_path.iter())
        .chain(alias_to_path.iter());
    for (label, path) in candidates {
        let c_tokens: HashSet<String> = tokenize_stemmed(label).into_iter().collect();
        if c_tokens.is_empty() {
            continue;
        }
        let overlap = q_tokens.intersection(&c_tokens).count() as f64;
        if overlap == 0.0 {
            continue;
        }
        let jaccard = overlap / (q_tokens.len() + c_tokens.len()) as f64 * 2.0;
        if jaccard >= 0.5 {
            match best {
                Some((best_s, best_p))
                    if best_s > jaccard || (best_s == jaccard && best_p <= path.as_str()) => {}
                _ => best = Some((jaccard, path.as_str())),
            }
        }
    }
    best.map(|(_, p)| p.to_string())
}

fn resolve_explicit_link(
    src_folder: &str,
    src_rel_path: &str,
    raw_target: &str,
    kind: &ExplicitLinkKind,
    nodes: &BTreeMap<String, GraphNode>,
    stem_to_path: &HashMap<String, String>,
    title_to_path: &HashMap<String, String>,
    alias_to_path: &HashMap<String, String>,
) -> Option<String> {
    let (raw_file, raw_anchor) = match raw_target.split_once('#') {
        Some((f, a)) => (f.trim(), Some(a.trim())),
        None => (raw_target.trim(), None),
    };

    let target_file = if raw_file.is_empty() {
        src_rel_path.to_string()
    } else {
        let decoded = percent_decode(raw_file);
        match kind {
            ExplicitLinkKind::Markdown => {
                let combined = if src_folder.is_empty() {
                    decoded
                } else {
                    format!("{src_folder}/{decoded}")
                };
                normalize_joined_path(&combined)
            }
            ExplicitLinkKind::Wikilink => {
                let lower = decoded.to_lowercase();
                let with_md = if lower.ends_with(".md") {
                    decoded
                } else {
                    format!("{decoded}.md")
                };
                if nodes.contains_key(&with_md) {
                    with_md
                } else if let Some(p) = stem_to_path.get(&lower) {
                    p.clone()
                } else if let Some(p) = title_to_path.get(&lower) {
                    p.clone()
                } else if let Some(p) = alias_to_path.get(&lower) {
                    p.clone()
                } else {
                    return None;
                }
            }
        }
    };

    if !nodes.contains_key(&target_file) {
        return None;
    }

    if let Some(anchor_raw) = raw_anchor {
        let slug = slugify(anchor_raw);
        let exact = format!("{target_file}#{slug}");
        if nodes.contains_key(&exact) {
            return Some(exact);
        }
        // Fallback: match any nested breadcrumb ending in "/<slug>"
        let suffix = format!("/{slug}");
        let prefix = format!("{target_file}#");
        for id in nodes.keys() {
            if id.starts_with(&prefix) && id.ends_with(&suffix) {
                return Some(id.clone());
            }
        }
    }

    Some(target_file)
}

fn normalize_joined_path(path: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack.join("/")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Recursively load all parsed files and shadow link entries across `vault_root`,
/// its discovered nested sub-projects, and any parent-level `_cross.json` links.
/// All returned file paths and shadow link targets are normalized relative to `vault_root`.
fn load_aggregated_vault(
    vault_root: &Path,
    cfg: &Config,
) -> Result<(
    BTreeMap<String, ParsedFile>,
    Vec<(String, FileShadow)>,
    Vec<String>,
)> {
    let subprojects = discover_subprojects(vault_root, cfg)?;
    let mut files = load_or_build_cache(vault_root, cfg)?.files;
    let mut shadows: Vec<(String, FileShadow)> = Vec::new();
    let mut all_subprojects: Vec<String> = Vec::new();

    // 1. Own mirrored folder shadows (excluding any stale files from folders now owned by sub-projects)
    for (folder, folder_shadow) in load_all_folder_shadows(vault_root)? {
        if subprojects
            .iter()
            .any(|sp| path_is_in_subproject(&folder, sp))
        {
            continue;
        }
        for (file_name, file_shadow) in folder_shadow.files {
            let rel_path = if folder.is_empty() {
                file_name
            } else {
                format!("{folder}/{file_name}")
            };
            shadows.push((rel_path, file_shadow));
        }
    }

    // 2. Parent-level cross-project shadow links (_cross.json)
    let cross_shadow = load_cross_shadow(vault_root)?;
    for (rel_path, file_shadow) in cross_shadow.files {
        shadows.push((rel_path, file_shadow));
    }

    // 3. Recursively aggregate each direct sub-project, prefixing its paths with "<sp>/"
    for sp in subprojects {
        all_subprojects.push(sp.clone());
        let sp_root = vault_root.join(&sp);
        let sp_cfg = Config::load_or_default(&sp_root)?;
        let (sp_files, sp_shadows, nested_subprojects) = load_aggregated_vault(&sp_root, &sp_cfg)?;

        for nested in nested_subprojects {
            all_subprojects.push(format!("{sp}/{nested}"));
        }

        for (rel, mut pf) in sp_files {
            let prefixed = format!("{sp}/{rel}");
            pf.rel_path = prefixed.clone();
            files.insert(prefixed, pf);
        }

        for (rel, mut fshadow) in sp_shadows {
            let prefixed_src = format!("{sp}/{rel}");
            for sec_shadow in fshadow.sections.values_mut() {
                for slink in &mut sec_shadow.links {
                    slink.to = format!("{sp}/{}", slink.to);
                }
            }
            shadows.push((prefixed_src, fshadow));
        }
    }

    all_subprojects.sort();
    all_subprojects.dedup();
    Ok((files, shadows, all_subprojects))
}
