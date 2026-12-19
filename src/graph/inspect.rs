use super::*;

impl KnowledgeGraph {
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
