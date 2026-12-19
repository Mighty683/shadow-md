use crate::graph::KnowledgeGraph;

/// Self-contained single-file interactive HTML graph viewer (Material Design 3 Expressive, zero CDN deps).
///
/// The viewer template lives in `html_template.html` (edit it with full HTML/JS syntax
/// highlighting); the `%%...%%` tokens are replaced with the serialized graph data.
const TEMPLATE: &str = include_str!("html_template.html");

pub fn render_html(graph: &KnowledgeGraph, _include_structural: bool) -> String {
    let nodes_json = serde_json::to_string(&graph.nodes.values().collect::<Vec<_>>())
        .unwrap_or_else(|_| "[]".to_string());

    let edges_json =
        serde_json::to_string(&graph.edges).unwrap_or_else(|_| "[]".to_string());

    let subprojects_json = serde_json::to_string(&graph.subprojects)
        .unwrap_or_else(|_| "[]".to_string());

    TEMPLATE
        .replace("%%NODES_JSON%%", &nodes_json)
        .replace("%%EDGES_JSON%%", &edges_json)
        .replace("%%SUBPROJECTS_JSON%%", &subprojects_json)
}
