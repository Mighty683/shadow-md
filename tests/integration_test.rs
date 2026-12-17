use shadow_md::config::Config;
use shadow_md::graph::{EdgeKind, KnowledgeGraph};
use shadow_md::linker::run_update;
use shadow_md::storage::folder_shadow_path;
use shadow_md::viz::{render_dot, render_html, render_mermaid};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn write_note(root: &Path, rel: &str, content: &str) {
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(full, content).unwrap();
}

#[test]
fn full_lifecycle_mirrored_storage_incremental_update_and_locate() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let oauth_md = r#"# OAuth Architecture

Our authentication service issues short-lived JWT access tokens and rotating refresh tokens.

## Token Flow

### Refresh Rotation

When a refresh token expires or is replayed, revoke the entire token family immediately and force re-authentication.
See also [[Security Policy]].
"#;

    let security_md = r#"# Security Policy

Baseline security rules for all backend services. #security

## JWT Expiry

Access tokens must expire within 15 minutes. Refresh rotation revokes compromised token families and logs an audit event.
"#;

    let incident_md = r#"# Outage 2026-04

## Root Cause

A bug in refresh rotation caused expired JWT tokens to loop indefinitely during re-authentication.
"#;

    write_note(root, "projects/auth/oauth.md", oauth_md);
    write_note(root, "notes/security.md", security_md);
    write_note(root, "incidents/outage-2026.md", incident_md);

    let cfg = Config::default();
    cfg.save(root).unwrap();

    // 1. Full initial update
    let report = run_update(root, &cfg, None).unwrap();
    assert_eq!(report.reparsed_files, 3);
    assert!(report.total_shadow_links_written > 0);

    // 2. Verify user .md files were NEVER modified
    assert_eq!(
        fs::read_to_string(root.join("projects/auth/oauth.md")).unwrap(),
        oauth_md
    );
    assert_eq!(
        fs::read_to_string(root.join("notes/security.md")).unwrap(),
        security_md
    );

    // 3. Verify mirrored per-folder shadow files exist under .shadow-md/ (and zero dotfiles in note folders)
    assert!(folder_shadow_path(root, "projects/auth").exists());
    assert!(folder_shadow_path(root, "notes").exists());
    assert!(folder_shadow_path(root, "incidents").exists());
    assert!(!root.join("projects/auth/.shadow-md.json").exists());

    // 4. Build unified graph and verify explicit + shadow + structural edges coexist
    let graph = KnowledgeGraph::build(root, &cfg).unwrap();
    let has_explicit = graph.edges.iter().any(|e| e.kind == EdgeKind::Explicit);
    let has_shadow = graph.edges.iter().any(|e| e.kind == EdgeKind::Shadow && !e.stale);
    let has_structural = graph.edges.iter().any(|e| e.kind == EdgeKind::Structural);
    assert!(has_explicit, "expected explicit wikilink edge");
    assert!(has_shadow, "expected tool-generated shadow edge");
    assert!(has_structural, "expected structural heading/folder edge");

    // 5. Standalone locate query (no LLM) pinpoints refresh rotation / JWT expiry sections
    let hits = graph.locate("how do we handle expired refresh tokens?", 5);
    assert!(!hits.is_empty());
    let top_ids: Vec<&str> = hits.iter().map(|h| h.node_id.as_str()).collect();
    assert!(
        top_ids
            .iter()
            .any(|id| id.contains("refresh-rotation") || id.contains("jwt-expiry")),
        "expected refresh-rotation or jwt-expiry in top hits, got: {top_ids:?}"
    );

    // 6. Scoped incremental update: edit ONLY incidents/outage-2026.md and update just that file
    let updated_incident = r#"# Outage 2026-04

## Root Cause

A bug in refresh rotation caused expired JWT tokens to loop indefinitely. Fixed by revoking token family on replay.
"#;
    write_note(root, "incidents/outage-2026.md", updated_incident);
    let inc_report =
        run_update(root, &cfg, Some(Path::new("incidents/outage-2026.md"))).unwrap();
    assert_eq!(inc_report.updated_shadow_files, vec![".shadow-md/incidents.json"]);

    // 7. Visualizations produce non-empty Mermaid, DOT, and standalone HTML
    assert!(render_mermaid(&graph, false).starts_with("flowchart LR"));
    assert!(render_dot(&graph, false).starts_with("digraph shadow_md"));
    assert!(render_html(&graph, false).contains("<canvas"));
}

#[test]
fn detects_stale_shadow_links_when_target_heading_is_removed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_note(
        root,
        "a/source.md",
        "# Source\n\n## Alpha\n\nDiscusses quantum entanglement calibration metrics in detail.\n",
    );
    write_note(
        root,
        "b/target.md",
        "# Target\n\n## Calibration\n\nQuantum entanglement calibration metrics are measured hourly.\n",
    );

    let cfg = Config::default();
    cfg.save(root).unwrap();
    run_update(root, &cfg, None).unwrap();

    // Now delete the ## Calibration heading in b/target.md WITHOUT re-updating a/source.md
    write_note(root, "b/target.md", "# Target\n\nUnrelated content.\n");
    run_update(root, &cfg, Some(Path::new("b/target.md"))).unwrap();

    // Outgoing shadow link from a/source.md -> b/target.md#target/calibration should be flagged stale!
    let graph = KnowledgeGraph::build(root, &cfg).unwrap();
    let has_stale = graph
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Shadow && e.stale);
    assert!(
        has_stale,
        "expected stale shadow edge after target heading was deleted"
    );
}
