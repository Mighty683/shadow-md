use crate::graph::KnowledgeGraph;

/// Self-contained single-file interactive HTML graph viewer (Material Design 3 Expressive, zero CDN deps).
///
/// The viewer template lives in `html_template.html` (edit it with full HTML/JS syntax
/// highlighting); the `%%...%%` tokens are replaced with the serialized graph data.
const TEMPLATE: &str = include_str!("html_template.html");

/// Serialize a value to JSON that is safe to embed verbatim inside an HTML `<script>` tag.
fn to_script_safe_json<T: serde::Serialize>(value: &T) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "[]".to_string());
    raw.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn render_html(graph: &KnowledgeGraph, include_structural: bool) -> String {
    let nodes_json = to_script_safe_json(&graph.nodes.values().collect::<Vec<_>>());
    let edges_json = to_script_safe_json(&graph.edges);
    let subprojects_json = to_script_safe_json(&graph.subprojects);
    let include_structural_js = if include_structural { "true" } else { "false" };

    TEMPLATE
        .replace("%%NODES_JSON%%", &nodes_json)
        .replace("%%EDGES_JSON%%", &edges_json)
        .replace("%%SUBPROJECTS_JSON%%", &subprojects_json)
        .replace("%%INCLUDE_STRUCTURAL%%", include_structural_js)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_safe_json_escapes_script_breakout() {
        let payload = vec!["</script><script>alert(1)</script>"];
        let encoded = to_script_safe_json(&payload);
        assert!(!encoded.contains("</script>"));
        assert!(encoded.contains("\\u003c/script\\u003e"));
    }
}
