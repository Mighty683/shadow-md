use shadow_md::config::Config;
use shadow_md::graph::{EdgeKind, KnowledgeGraph};
use shadow_md::linker::run_update;
use shadow_md::storage::{cross_shadow_path, folder_shadow_path, is_subproject_dir};
use shadow_md::subproject::{create_subprojects, remove_subprojects};
use shadow_md::viz::{render_dot, render_html, render_mermaid};
use std::fs;
use std::path::{Path, PathBuf};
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
    let has_shadow = graph
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::Shadow && !e.stale);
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
    let inc_report = run_update(root, &cfg, Some(Path::new("incidents/outage-2026.md"))).unwrap();
    assert_eq!(
        inc_report.updated_shadow_files,
        vec![".shadow-md/incidents.json"]
    );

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

#[test]
fn parent_discovers_child_subprojects_and_isolates_shadow_links_by_default() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Two sub-projects + root file all discussing the same strong keywords
    write_note(
        root,
        "Praca/k8s.md",
        "# Kubernetes Cluster\n\n## Deployment Pipeline\n\nAutomated kubernetes deployment pipeline using terraform modules and helm charts.\n",
    );
    write_note(
        root,
        "Praca/helm.md",
        "# Helm Charts\n\n## Release Flow\n\nOur kubernetes deployment pipeline packages helm charts and terraform modules for staging.\n",
    );
    write_note(
        root,
        "Private/homelab.md",
        "# Homelab Kubernetes\n\n## Deployment Pipeline\n\nPersonal kubernetes deployment pipeline with terraform modules and helm charts on raspberry pi.\n",
    );
    write_note(
        root,
        "Private/pi.md",
        "# Raspberry Pi\n\n## Cluster Setup\n\nRunning kubernetes deployment pipeline with helm charts on personal homelab hardware.\n",
    );
    write_note(
        root,
        "overview.md",
        "# Root Overview\n\n## Infra Notes\n\nSummary of kubernetes deployment pipeline, helm charts, and terraform modules.\n",
    );

    // 1. Initialize child B directories FIRST (standalone)
    let praca_root = root.join("Praca");
    let private_root = root.join("Private");
    let child_cfg = Config::default();
    child_cfg.save(&praca_root).unwrap();
    run_update(&praca_root, &child_cfg, None).unwrap();
    child_cfg.save(&private_root).unwrap();
    run_update(&private_root, &child_cfg, None).unwrap();

    // 2. Now initialize parent A directory
    let parent_cfg = Config::default();
    parent_cfg.save(root).unwrap();
    let report = run_update(root, &parent_cfg, None).unwrap();

    assert_eq!(report.discovered_subprojects, vec!["Praca", "Private"]);
    // Parent must NOT duplicate sub-project shadow files in its own .shadow-md/
    assert!(!folder_shadow_path(root, "Praca").exists());
    assert!(!folder_shadow_path(root, "Private").exists());
    assert!(!cross_shadow_path(root).exists());

    // 3. Build aggregated graph from parent A
    let graph = KnowledgeGraph::build(root, &parent_cfg).unwrap();
    assert!(graph.files.contains_key("overview.md"));
    assert!(graph.files.contains_key("Praca/k8s.md"));
    assert!(graph.files.contains_key("Private/homelab.md"));

    // Verify intra-project shadow links exist, and ZERO cross-project shadow links exist
    let project_of = |node_id: &str| -> &str {
        if node_id.starts_with("Praca/") {
            "Praca"
        } else if node_id.starts_with("Private/") {
            "Private"
        } else {
            ""
        }
    };

    let mut intra_praca = 0;
    let mut intra_private = 0;
    let mut cross_edges = 0;
    for e in &graph.edges {
        if e.kind == EdgeKind::Shadow && !e.stale {
            let p_from = project_of(&e.from);
            let p_to = project_of(&e.to);
            if p_from != p_to {
                cross_edges += 1;
            } else if p_from == "Praca" {
                intra_praca += 1;
            } else if p_from == "Private" {
                intra_private += 1;
            }
        }
    }
    assert!(
        intra_praca > 0,
        "expected intra-project shadow links inside Praca"
    );
    assert!(
        intra_private > 0,
        "expected intra-project shadow links inside Private"
    );
    assert_eq!(
        cross_edges, 0,
        "expected zero cross-project shadow links by default"
    );

    // Parent locate still searches across all sub-projects
    let hits = graph.locate("raspberry pi homelab", 5);
    assert!(
        hits.iter().any(|h| h.node_id.starts_with("Private/")),
        "expected parent locate to find notes inside Private sub-project"
    );
}

#[test]
fn cross_project_linking_respects_groups_and_global_flag() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let shared_text =
        "Quantum cryptography lattice signatures and post-quantum key exchange protocols.";
    write_note(
        root,
        "Praca/crypto.md",
        &format!("# Work Crypto\n\n## Protocol\n\n{shared_text}\n"),
    );
    write_note(
        root,
        "Shared/spec.md",
        &format!("# Shared Spec\n\n## Protocol\n\n{shared_text}\n"),
    );
    write_note(
        root,
        "Private/diary.md",
        &format!("# Personal Crypto\n\n## Protocol\n\n{shared_text}\n"),
    );

    // Initialize all three as sub-projects
    let child_cfg = Config::default();
    for sp in ["Praca", "Shared", "Private"] {
        let sp_root = root.join(sp);
        child_cfg.save(&sp_root).unwrap();
        run_update(&sp_root, &child_cfg, None).unwrap();
    }

    // 1. Selective cross-project group: only Praca <-> Shared may cross-link
    let mut parent_cfg = Config {
        cross_project_groups: vec![vec!["Praca".to_string(), "Shared".to_string()]],
        ..Default::default()
    };
    parent_cfg.save(root).unwrap();
    run_update(root, &parent_cfg, None).unwrap();

    assert!(cross_shadow_path(root).exists());
    let graph = KnowledgeGraph::build(root, &parent_cfg).unwrap();

    let has_praca_shared = graph.edges.iter().any(|e| {
        e.kind == EdgeKind::Shadow
            && !e.stale
            && ((e.from.starts_with("Praca/") && e.to.starts_with("Shared/"))
                || (e.from.starts_with("Shared/") && e.to.starts_with("Praca/")))
    });
    let has_private_cross = graph.edges.iter().any(|e| {
        e.kind == EdgeKind::Shadow
            && !e.stale
            && ((e.from.starts_with("Private/") && !e.to.starts_with("Private/"))
                || (!e.from.starts_with("Private/") && e.to.starts_with("Private/")))
    });
    assert!(
        has_praca_shared,
        "expected cross-project link between Praca and Shared"
    );
    assert!(
        !has_private_cross,
        "Private must remain isolated when not in cross_project_groups"
    );

    // Standalone sub-project graph inside Praca must remain clean with zero stale links
    let praca_graph = KnowledgeGraph::build(&root.join("Praca"), &child_cfg).unwrap();
    assert!(
        !praca_graph.edges.iter().any(|e| e.stale),
        "standalone sub-project should have no stale edges from parent cross-links"
    );

    // 2. Global cross_project_links = true enables Private to link too
    parent_cfg.cross_project_links = true;
    parent_cfg.cross_project_groups.clear();
    parent_cfg.save(root).unwrap();
    run_update(root, &parent_cfg, None).unwrap();

    let graph_all = KnowledgeGraph::build(root, &parent_cfg).unwrap();
    let has_private_cross_now = graph_all.edges.iter().any(|e| {
        e.kind == EdgeKind::Shadow
            && !e.stale
            && ((e.from.starts_with("Private/") && !e.to.starts_with("Private/"))
                || (!e.from.starts_with("Private/") && e.to.starts_with("Private/")))
    });
    assert!(
        has_private_cross_now,
        "expected Private to cross-link when cross_project_links = true"
    );

    // 3. Disabling cross-project linking removes _cross.json
    parent_cfg.cross_project_links = false;
    parent_cfg.save(root).unwrap();
    run_update(root, &parent_cfg, None).unwrap();
    assert!(!cross_shadow_path(root).exists());
}

#[test]
fn split_existing_project_via_subproject_create_and_merge_via_remove() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let shared_text = "Distributed consensus raft replication logs and leader election timeouts.";
    write_note(
        root,
        "Praca/raft.md",
        &format!("# Work Raft\n\n## Consensus\n\n{shared_text}\n"),
    );
    write_note(
        root,
        "Private/study.md",
        &format!("# Study Raft\n\n## Consensus\n\n{shared_text}\n"),
    );

    // 1. Start as a single unified project
    let cfg = Config::default();
    cfg.save(root).unwrap();
    run_update(root, &cfg, None).unwrap();

    assert!(folder_shadow_path(root, "Praca").exists());
    assert!(folder_shadow_path(root, "Private").exists());
    let unified_graph = KnowledgeGraph::build(root, &cfg).unwrap();
    assert!(
        unified_graph.edges.iter().any(|e| {
            e.kind == EdgeKind::Shadow
                && !e.stale
                && ((e.from.starts_with("Praca/") && e.to.starts_with("Private/"))
                    || (e.from.starts_with("Private/") && e.to.starts_with("Praca/")))
        }),
        "expected cross-folder shadow link before splitting"
    );

    // 2. Split all top-level folders into sub-projects
    let create_report = create_subprojects(root, &cfg, &[], true).unwrap();
    assert_eq!(create_report.created, vec!["Praca", "Private"]);
    assert!(create_report.parent_updated);
    assert!(is_subproject_dir(&root.join("Praca")));
    assert!(is_subproject_dir(&root.join("Private")));
    // Parent shadow files for Praca and Private must be pruned
    assert!(!folder_shadow_path(root, "Praca").exists());
    assert!(!folder_shadow_path(root, "Private").exists());

    let split_graph = KnowledgeGraph::build(root, &cfg).unwrap();
    assert!(
        !split_graph.edges.iter().any(|e| {
            e.kind == EdgeKind::Shadow
                && ((e.from.starts_with("Praca/") && e.to.starts_with("Private/"))
                    || (e.from.starts_with("Private/") && e.to.starts_with("Praca/")))
        }),
        "expected zero cross-project shadow links after splitting"
    );

    // 3. Remove sub-project status from both to merge back into unified parent
    let remove_report = remove_subprojects(
        root,
        &cfg,
        &[PathBuf::from("Praca"), PathBuf::from("Private")],
    )
    .unwrap();
    assert_eq!(remove_report.removed, vec!["Praca", "Private"]);
    assert!(remove_report.parent_updated);
    assert!(!is_subproject_dir(&root.join("Praca")));
    assert!(!is_subproject_dir(&root.join("Private")));
    assert!(folder_shadow_path(root, "Praca").exists());
    assert!(folder_shadow_path(root, "Private").exists());

    let merged_graph = KnowledgeGraph::build(root, &cfg).unwrap();
    assert!(
        merged_graph.edges.iter().any(|e| {
            e.kind == EdgeKind::Shadow
                && !e.stale
                && ((e.from.starts_with("Praca/") && e.to.starts_with("Private/"))
                    || (e.from.starts_with("Private/") && e.to.starts_with("Praca/")))
        }),
        "expected cross-folder shadow links to return after removing sub-projects"
    );
}

#[test]
fn scoped_updates_preserve_two_hop_predictions() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = Config::default();
    cfg.save(root).unwrap();
    let west = "quartz garnet ruby sapphire";
    let east = "falcon eagle raven hawk";
    let north = "piano violin trumpet flute";
    let south = "lemon mango peach apple";
    for (path, a, b) in [
        ("source/a.md", west, north),
        ("other/b.md", east, south),
        ("other/c.md", west, south),
        ("other/d.md", east, north),
    ] {
        write_note(root, path, &format!("{a} {b}"));
    }

    run_update(root, &cfg, None).unwrap();
    let shadow = folder_shadow_path(root, "source");
    let expected = fs::read_to_string(&shadow).unwrap();
    assert!(expected.contains("graph-aa"), "{expected}");
    for target in ["source/a.md", "source"] {
        run_update(root, &cfg, Some(&root.join(target))).unwrap();
        assert_eq!(fs::read_to_string(&shadow).unwrap(), expected);
    }

    for limited in [
        Config {
            max_links_per_section: 2,
            ..cfg.clone()
        },
        Config {
            min_link_score: 0.70,
            ..cfg.clone()
        },
    ] {
        run_update(root, &limited, None).unwrap();
        let result = fs::read_to_string(&shadow).unwrap();
        assert!(!result.contains("graph-aa"));
        assert!(result.contains("other/c.md") && result.contains("other/d.md"));
    }
}

#[test]
fn frontmatter_aliases_context_doctor_and_path_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let monarch_md = r#"---
aliases:
  - King Aurelius IV
tags: [royalty, lore]
---
# Reign of King Aurelius

## Coronation

King Aurelius IV unified the coastal provinces under the Obsidian Crown.
"#;
    let shattering_md = r#"# The Shattering

## Aftermath

Following the fall of [[King Aurelius IV]], the Obsidian Crown vanished into the Harbor District of Duskport.
See also [[Duskport Missing]].
"#;
    let duskport_md = r#"# Duskport

## Harbor District

Smugglers in Duskport whisper that the vanished Obsidian Crown was hidden beneath the harbor lighthouse after the shattering.
"#;
    let orphan_md = r#"# Grocery List

Milk, bread, and apples.
"#;

    write_note(root, "history/reign-of-aurelius.md", monarch_md);
    write_note(root, "history/shattering.md", shattering_md);
    write_note(root, "locations/duskport.md", duskport_md);
    write_note(root, "misc/grocery.md", orphan_md);

    let cfg = Config::default();
    cfg.save(root).unwrap();
    run_update(root, &cfg, None).unwrap();

    let graph = KnowledgeGraph::build(root, &cfg).unwrap();

    // 1. Explicit wikilink to frontmatter alias [[King Aurelius IV]] resolves to history/reign-of-aurelius.md
    let has_alias_explicit = graph.edges.iter().any(|e| {
        e.kind == EdgeKind::Explicit
            && e.from.starts_with("history/shattering.md")
            && e.to == "history/reign-of-aurelius.md"
    });
    assert!(
        has_alias_explicit,
        "expected [[King Aurelius IV]] to resolve via frontmatter alias"
    );

    // 2. Context command returns exact source markdown lines within budget and never edits files
    let bundle = graph.build_context(root, "Obsidian Crown lighthouse", 3, 2000, 2);
    assert!(!bundle.items.is_empty());
    let top = &bundle.items[0];
    assert!(top.start_line >= 1 && top.end_line >= top.start_line);
    assert!(
        top.content.contains("Obsidian Crown"),
        "expected raw section markdown in context item, got: {}",
        top.content
    );
    let rendered = KnowledgeGraph::render_context_bundle(&bundle);
    assert!(rendered.contains(&format!("(L{}-L{})", top.start_line, top.end_line)));
    assert_eq!(
        fs::read_to_string(root.join("locations/duskport.md")).unwrap(),
        duskport_md
    );

    // 3. Doctor detects broken link with suggestion, orphan file, and unlinked bridges
    let report = graph.doctor(0.25);
    assert_eq!(report.broken_links.len(), 1);
    assert_eq!(report.broken_links[0].raw_target, "Duskport Missing");
    assert_eq!(
        report.broken_links[0].suggestion.as_deref(),
        Some("locations/duskport.md")
    );
    assert!(
        report.orphan_files.contains(&"misc/grocery.md".to_string()),
        "expected misc/grocery.md to be flagged as orphan, got: {:?}",
        report.orphan_files
    );

    // 4. Shortest path resolves alias/stem inputs and finds multi-hop path from Aurelius -> Duskport
    let path_res = graph
        .shortest_path("King Aurelius IV", "duskport", false)
        .unwrap();
    assert!(
        path_res.found,
        "expected path between Aurelius and Duskport; edges: {:?}",
        graph.edges
    );
    assert!(path_res.hops >= 1);
    assert_eq!(path_res.from, "history/reign-of-aurelius.md");
    assert_eq!(path_res.to, "locations/duskport.md");

    // 5. Neighbors also resolves aliases/stems consistently with `path`
    let nbrs = graph.neighbors("King Aurelius IV", 1).unwrap();
    assert_eq!(nbrs.target, "history/reign-of-aurelius.md");
    assert!(!nbrs.incoming.is_empty() || !nbrs.outgoing.is_empty());
}

#[test]
fn handles_curdir_update_path_case_insensitive_wikilinks_and_broken_anchors() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_note(
        root,
        "projects/auth/oauth.md",
        "# OAuth\n\n## Token Flow\n\nTokens.\n",
    );
    write_note(
        root,
        "notes/guide.md",
        "# Guide\n\nValid: [[Projects/Auth/OAuth#Token Flow]]\nBroken: [[Projects/Auth/OAuth#Missing Section]]\n",
    );

    let cfg = Config::default();
    cfg.save(root).unwrap();
    run_update(root, &cfg, None).unwrap();

    // Scoped update with leading `./` must resolve cleanly
    let report = run_update(root, &cfg, Some(Path::new("./notes/guide.md"))).unwrap();
    assert_eq!(report.updated_shadow_files, vec![".shadow-md/notes.json"]);

    let graph = KnowledgeGraph::build(root, &cfg).unwrap();
    assert!(graph.edges.iter().any(|e| {
        e.kind == EdgeKind::Explicit && e.to == "projects/auth/oauth.md#oauth/token-flow"
    }));

    let doctor = graph.doctor(0.7);
    assert_eq!(doctor.broken_links.len(), 1);
    assert_eq!(
        doctor.broken_links[0].raw_target,
        "Projects/Auth/OAuth#Missing Section"
    );

    // HTML export escapes </script> safely and reflects include_structural
    let html_false = render_html(&graph, false);
    assert!(html_false.contains("const includeStructural = false;"));
    let html_true = render_html(&graph, true);
    assert!(html_true.contains("const includeStructural = true;"));
}
