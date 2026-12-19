use super::*;

impl KnowledgeGraph {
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
                if id == sc
                    || id.starts_with(&format!("{sc}/"))
                    || id.starts_with(&format!("{sc}#"))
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

            if out.chars().count() + block.chars().count() > budget_chars {
                out.push_str("... [truncated to --budget]\n");
                break;
            }
            out.push_str(&block);
        }

        out
    }

    /// Return incoming and outgoing edges within `depth` hops of `target`.
    /// Accepts exact node IDs, paths, filename stems, titles, or frontmatter aliases.
    pub fn neighbors(&self, target: &str, depth: usize) -> Result<NeighborView> {
        let resolved = self.resolve_node_ref(target)?;

        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        visited.insert(resolved.clone());
        queue.push_back((resolved.clone(), 0));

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
            target: resolved,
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
                let raw_file = file_cache.entry(hit.rel_path.clone()).or_insert_with(|| {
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
                                .find(|s| {
                                    ParsedFile::node_id(&hit.rel_path, &s.anchor) == hit.node_id
                                })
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

            let header_overhead = hit.node_id.chars().count() + 64 + related.len() * 48;
            let remaining = budget_chars.saturating_sub(used_chars + header_overhead);
            if !items.is_empty() && remaining < 120 {
                break;
            }

            let raw_char_len = raw_slice.chars().count();
            let (content, truncated) = if raw_char_len <= remaining || budget_chars == 0 {
                (raw_slice, false)
            } else {
                let limit = remaining.max(80.min(budget_chars));
                let cut = byte_index_after_chars(&raw_slice, limit);
                (format!("{}\n... [truncated]", &raw_slice[..cut]), true)
            };

            used_chars += header_overhead + content.chars().count();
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
            return format!(
                "No matching context found for query: \"{}\"\n",
                bundle.query
            );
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
                    out.push_str(&format!(
                        "- {} {} [{}, w={:.2}] ({})\n",
                        rel.direction,
                        rel.node_id,
                        rel.kind.as_str(),
                        rel.weight,
                        rel.reason
                    ));
                }
                out.push('\n');
            }
        }
        out
    }
}

fn byte_index_after_chars(s: &str, max_chars: usize) -> usize {
    s.char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}
