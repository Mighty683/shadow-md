use super::*;

impl KnowledgeGraph {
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
}
