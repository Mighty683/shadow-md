use crate::graph::{EdgeKind, KnowledgeGraph};

pub fn render_dot(graph: &KnowledgeGraph, include_structural: bool) -> String {
    let mut out = String::from(
        "digraph shadow_md {\n  rankdir=LR;\n  node [shape=box, fontname=\"sans-serif\"];\n",
    );
    for edge in &graph.edges {
        if !include_structural && edge.kind == EdgeKind::Structural {
            continue;
        }
        let style = match (edge.kind, edge.stale) {
            (EdgeKind::Explicit, _) => "color=\"#2563eb\", style=solid",
            (EdgeKind::Shadow, true) => "color=\"#dc2626\", style=dotted, label=\"stale\"",
            (EdgeKind::Shadow, false) => "color=\"#16a34a\", style=dashed",
            (EdgeKind::Structural, _) => "color=\"#94a3b8\", style=solid",
        };
        let from = edge.from.replace('"', "\\\"");
        let to = edge.to.replace('"', "\\\"");
        out.push_str(&format!("  \"{from}\" -> \"{to}\" [{style}];\n"));
    }
    out.push_str("}\n");
    out
}
