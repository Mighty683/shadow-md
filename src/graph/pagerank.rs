use super::*;

impl KnowledgeGraph {
    /// Run Personalized PageRank over the unified graph (bidirectional weighted transitions).
    /// Uses dense `0..n` indexing and O(N) dangling-mass distribution per iteration.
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

        let id_to_idx: HashMap<&str, usize> = node_ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), i))
            .collect();

        // Normalize teleport vector over dense indices
        let mut teleport = vec![0.0f64; n];
        let seed_sum: f64 = seeds
            .iter()
            .filter(|(k, _)| id_to_idx.contains_key(k.as_str()))
            .map(|(_, &v)| v)
            .sum();
        if seed_sum > 0.0 {
            for (k, &v) in seeds {
                if let Some(&idx) = id_to_idx.get(k.as_str()) {
                    teleport[idx] = v / seed_sum;
                }
            }
        } else {
            let uniform = 1.0 / n as f64;
            teleport.fill(uniform);
        }

        // Build bidirectional weighted adjacency list (skip stale edges) and pre-normalize row weights
        let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        for edge in &self.edges {
            if edge.stale {
                continue;
            }
            let (Some(&u), Some(&v)) = (
                id_to_idx.get(edge.from.as_str()),
                id_to_idx.get(edge.to.as_str()),
            ) else {
                continue;
            };
            adj[u].push((v, edge.weight));
            // Reverse edge (backlink propagation) at slightly lower weight
            adj[v].push((u, edge.weight * 0.85));
        }

        for nbrs in &mut adj {
            let w_sum: f64 = nbrs.iter().map(|(_, w)| *w).sum();
            if w_sum > 0.0 {
                for (_, w) in nbrs.iter_mut() {
                    *w /= w_sum;
                }
            } else {
                nbrs.clear();
            }
        }

        let mut rank = teleport.clone();
        let mut next = vec![0.0f64; n];

        for _ in 0..iterations {
            for (dst, &tp) in next.iter_mut().zip(teleport.iter()) {
                *dst = (1.0 - damping) * tp;
            }

            let mut dangling_mass = 0.0f64;
            for (u, &r_u) in rank.iter().enumerate() {
                if r_u <= 0.0 {
                    continue;
                }
                if adj[u].is_empty() {
                    dangling_mass += r_u;
                } else {
                    let scaled = damping * r_u;
                    for &(v, prob) in &adj[u] {
                        next[v] += scaled * prob;
                    }
                }
            }

            if dangling_mass > 0.0 {
                let scaled_dangling = damping * dangling_mass;
                for (dst, &tp) in next.iter_mut().zip(teleport.iter()) {
                    *dst += scaled_dangling * tp;
                }
            }

            std::mem::swap(&mut rank, &mut next);
        }

        node_ids
            .into_iter()
            .zip(rank)
            .map(|(id, r)| (id.clone(), r))
            .collect()
    }
}
