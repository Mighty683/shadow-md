use crate::graph::{EdgeKind, KnowledgeGraph, NodeKind};
use std::collections::{HashMap, HashSet};

pub fn render_mermaid(graph: &KnowledgeGraph, include_structural: bool) -> String {
    let mut out = String::from("flowchart LR\n");
    let mut id_map: HashMap<&str, String> = HashMap::new();
    let mut active_nodes: HashSet<&str> = HashSet::new();

    for edge in &graph.edges {
        if !include_structural && edge.kind == EdgeKind::Structural {
            continue;
        }
        active_nodes.insert(edge.from.as_str());
        active_nodes.insert(edge.to.as_str());
    }

    // If no non-structural edges exist, include all file nodes
    if active_nodes.is_empty() {
        for (id, node) in &graph.nodes {
            if node.kind == NodeKind::File {
                active_nodes.insert(id.as_str());
            }
        }
    }

    let mut sorted_nodes: Vec<&str> = active_nodes.into_iter().collect();
    sorted_nodes.sort();

    for (i, &nid) in sorted_nodes.iter().enumerate() {
        let short = format!("n{i}");
        let label = nid.replace('"', "'");
        out.push_str(&format!("  {short}[\"{label}\"]\n"));
        id_map.insert(nid, short);
    }

    for edge in &graph.edges {
        if !include_structural && edge.kind == EdgeKind::Structural {
            continue;
        }
        if let (Some(a), Some(b)) = (id_map.get(edge.from.as_str()), id_map.get(edge.to.as_str())) {
            let arrow = match (edge.kind, edge.stale) {
                (EdgeKind::Explicit, _) => "-->",
                (EdgeKind::Shadow, true) => "-. stale .->",
                (EdgeKind::Shadow, false) => "-. shadow .->",
                (EdgeKind::Structural, _) => "---",
            };
            out.push_str(&format!("  {a} {arrow} {b}\n"));
        }
    }

    out
}
