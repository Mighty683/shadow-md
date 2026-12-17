use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use shadow_md::config::Config;
use shadow_md::graph::{EdgeKind, KnowledgeGraph};
use shadow_md::linker::run_update;
use shadow_md::storage::discover_subprojects;
use shadow_md::subproject::{create_subprojects, remove_subprojects};
use shadow_md::viz::{render_dot, render_html, render_mermaid};
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "shadow-md",
    version,
    about = "Fast, non-invasive Shadow DOM knowledge graph CLI for Markdown notes"
)]
struct Cli {
    /// Path to the Markdown vault root (defaults to current working directory)
    #[arg(long, global = true, default_value = ".")]
    vault: PathBuf,

    /// Opt-in to Strategy C (hybrid local embeddings, requires --features embeddings)
    #[arg(long, global = true)]
    embeddings: bool,

    /// Override embedding model (paraphrase-ml-minilm-q, multilingual-e5-small, multilingual-e5-base, bge-m3)
    #[arg(long, global = true)]
    model: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, ValueEnum)]
enum VizFormat {
    Mermaid,
    Dot,
    Html,
}

#[derive(Subcommand)]
enum SubprojectAction {
    /// Create sub-project(s) from existing folder(s), splitting them into isolated sub-divisions
    Create {
        /// Folder path(s) relative to the vault to turn into sub-projects
        paths: Vec<PathBuf>,

        /// Turn all top-level subfolders into sub-projects
        #[arg(long)]
        all: bool,
    },

    /// Remove sub-project status from folder(s) and merge them back into the parent project
    Remove {
        /// Sub-project folder path(s) relative to the vault
        paths: Vec<PathBuf>,
    },

    /// List discovered sub-projects and current cross-project linking rules
    List,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize .shadow-md/ config and run initial vault scan
    Init,

    /// Incrementally reparse a file, folder, or full vault and update mirrored shadow files
    Update {
        /// Optional file or folder path relative to the vault (omit to update full vault)
        path: Option<PathBuf>,
    },

    /// Find exact file#heading locations where an answer lives (no LLM required)
    Locate {
        /// Natural-language question or search query
        query: String,

        /// Maximum number of locations to return
        #[arg(short = 'k', long, default_value_t = 5)]
        top_k: usize,

        /// Output machine-readable JSON for agents
        #[arg(long)]
        json: bool,
    },

    /// Pack matching note sections and 1-hop related pointers within a character budget (1-call context for agents)
    Context {
        /// Natural-language question or search query
        query: String,

        /// Maximum number of sections to pack
        #[arg(short = 'k', long, default_value_t = 5)]
        top_k: usize,

        /// Maximum character budget for the packed context
        #[arg(long, default_value_t = 4000)]
        budget: usize,

        /// Maximum number of related 1-hop links listed per section
        #[arg(long, default_value_t = 2)]
        neighbors: usize,

        /// Output machine-readable JSON for agents
        #[arg(long)]
        json: bool,
    },

    /// Inspect vault health (broken explicit links, stale shadows, orphan files, high-confidence unlinked bridges)
    Doctor {
        /// Minimum shadow link score [0.0..1.0] to report as an unlinked bridge
        #[arg(long, default_value_t = 0.70)]
        bridge_threshold: f64,

        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Find the weighted shortest path connecting two notes or #headings
    Path {
        /// Source node ID, path, filename stem, title, or alias
        from: String,

        /// Target node ID, path, filename stem, title, or alias
        to: String,

        /// Also allow traversing structural folder-sibling edges
        #[arg(long)]
        include_structural: bool,

        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Print a Ripwire-style compact, PageRank-ordered map of the vault or a subtree
    Map {
        /// Optional relative folder or file path to scope the map
        scope: Option<String>,

        /// Maximum character budget for the output
        #[arg(long, default_value_t = 4000)]
        budget: usize,
    },

    /// Inspect incoming and outgoing explicit, structural, and shadow links for a node
    Neighbors {
        /// Node ID, e.g. "projects/auth/oauth.md" or "projects/auth/oauth.md#token-flow"
        node: String,

        /// Traversal depth
        #[arg(long, default_value_t = 1)]
        depth: usize,

        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Render the shadow graph as Mermaid, Graphviz DOT, or standalone interactive HTML
    Viz {
        /// Output format
        #[arg(long, value_enum, default_value_t = VizFormat::Mermaid)]
        format: VizFormat,

        /// Include structural folder/heading edges in visualization
        #[arg(long)]
        include_structural: bool,

        /// Optional output file path (prints to stdout if omitted)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },

    /// Manage nested sub-projects (create/split, remove/merge, or list)
    Subproject {
        #[command(subcommand)]
        action: SubprojectAction,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let vault_root = cli.vault.canonicalize().unwrap_or(cli.vault);
    let mut cfg = Config::load_or_default(&vault_root)?;
    if cli.embeddings {
        cfg.embeddings = true;
        cfg.strategy = "hybrid".to_string();
    }
    if let Some(m) = cli.model {
        cfg.embedding_model = m;
    }

    match cli.command {
        Commands::Init => {
            cfg.save(&vault_root)?;
            let report = run_update(&vault_root, &cfg, None)?;
            println!(
                "Initialized .shadow-md/ in {}\n  reparsed files: {}\n  shadow files updated: {}\n  shadow links written: {}",
                vault_root.display(),
                report.reparsed_files,
                report.updated_shadow_files.len(),
                report.total_shadow_links_written
            );
            if !report.discovered_subprojects.is_empty() {
                println!(
                    "  sub-projects discovered: {}",
                    report.discovered_subprojects.join(", ")
                );
            }
        }
        Commands::Update { path } => {
            if !Config::config_path(&vault_root).exists() {
                cfg.save(&vault_root)?;
            }
            let report = run_update(&vault_root, &cfg, path.as_deref())?;
            println!(
                "Updated shadow graph:\n  reparsed files: {}\n  removed files: {}\n  shadow links written: {}\n  shadow files touched: {}",
                report.reparsed_files,
                report.removed_files,
                report.total_shadow_links_written,
                if report.updated_shadow_files.is_empty() {
                    "(none)".to_string()
                } else {
                    report.updated_shadow_files.join(", ")
                }
            );
            if !report.discovered_subprojects.is_empty() {
                println!(
                    "  sub-projects discovered: {}",
                    report.discovered_subprojects.join(", ")
                );
            }
        }
        Commands::Locate { query, top_k, json } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let hits = graph.locate(&query, top_k);
            if json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else if hits.is_empty() {
                println!("No matching locations found for query: {query}");
            } else {
                println!("Top locations for: \"{query}\"\n");
                for (i, hit) in hits.iter().enumerate() {
                    let span = if hit.start_line > 0 {
                        format!(" (L{}-L{})", hit.start_line, hit.end_line)
                    } else {
                        String::new()
                    };
                    println!(
                        "{}. {}{}  [score: {:.4}, {}]",
                        i + 1,
                        hit.node_id,
                        span,
                        hit.score,
                        hit.provenance
                    );
                    if !hit.matched_terms.is_empty() {
                        println!("   matched: {}", hit.matched_terms.join(", "));
                    }
                    for via in &hit.connected_via {
                        println!("   via: {via}");
                    }
                }
            }
        }
        Commands::Context {
            query,
            top_k,
            budget,
            neighbors,
            json,
        } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let bundle = graph.build_context(&vault_root, &query, top_k, budget, neighbors);
            if json {
                println!("{}", serde_json::to_string_pretty(&bundle)?);
            } else {
                print!("{}", KnowledgeGraph::render_context_bundle(&bundle));
            }
        }
        Commands::Doctor {
            bridge_threshold,
            json,
        } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let report = graph.doctor(bridge_threshold);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "shadow-md doctor (files: {}, nodes: {}, edges: {})\n",
                    report.total_files, report.total_nodes, report.total_edges
                );
                println!("Broken explicit links ({}):", report.broken_links.len());
                for b in &report.broken_links {
                    if let Some(ref sug) = b.suggestion {
                        println!("  - {} -> [[{}]] (did you mean: {sug}?)", b.from, b.raw_target);
                    } else {
                        println!("  - {} -> [[{}]]", b.from, b.raw_target);
                    }
                }
                println!("\nStale shadow links ({}):", report.stale_shadow_links.len());
                for s in report.stale_shadow_links.iter().take(20) {
                    println!("  - {} -> {} [STALE]", s.from, s.to);
                }
                if report.stale_shadow_links.len() > 20 {
                    println!("  ... and {} more", report.stale_shadow_links.len() - 20);
                }
                println!("\nOrphan files ({}):", report.orphan_files.len());
                for o in &report.orphan_files {
                    println!("  - {o}");
                }
                println!(
                    "\nHigh-confidence unlinked bridges (score >= {:.2}, {} found):",
                    bridge_threshold,
                    report.unlinked_bridges.len()
                );
                for br in report.unlinked_bridges.iter().take(15) {
                    println!(
                        "  - {} <-> {}  [score: {:.2}] ({})",
                        br.from, br.to, br.score, br.reason
                    );
                }
                if report.unlinked_bridges.len() > 15 {
                    println!("  ... and {} more", report.unlinked_bridges.len() - 15);
                }
            }
        }
        Commands::Path {
            from,
            to,
            include_structural,
            json,
        } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let res = graph.shortest_path(&from, &to, include_structural)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else if !res.found {
                println!("No path found between {} and {}.", res.from, res.to);
            } else if res.steps.is_empty() {
                println!("Start and target are the same node: {}", res.from);
            } else {
                println!(
                    "Shortest path: {} -> {} ({} hop(s), cost {:.3})\n",
                    res.from, res.to, res.hops, res.total_cost
                );
                for (i, step) in res.steps.iter().enumerate() {
                    let kind_str = match step.kind {
                        EdgeKind::Explicit => "explicit",
                        EdgeKind::Shadow => "shadow",
                        EdgeKind::Structural => "structural",
                    };
                    println!(
                        "{}. {} {} {}  [{}, w={:.2}] ({})",
                        i + 1,
                        step.from,
                        step.direction,
                        step.to,
                        kind_str,
                        step.weight,
                        step.reason
                    );
                }
            }
        }
        Commands::Map { scope, budget } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            print!("{}", graph.render_map(scope.as_deref(), budget));
        }
        Commands::Neighbors { node, depth, json } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let view = graph.neighbors(&node, depth)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&view)?);
            } else {
                println!("Node: {}\n", view.target);
                println!("Outgoing ({}):", view.outgoing.len());
                for e in &view.outgoing {
                    print_edge("->", &e.to, e.kind, e.weight, e.stale, &e.reason);
                }
                println!("\nIncoming ({}):", view.incoming.len());
                for e in &view.incoming {
                    print_edge("<-", &e.from, e.kind, e.weight, e.stale, &e.reason);
                }
            }
        }
        Commands::Viz {
            format,
            include_structural,
            out,
        } => {
            let graph = KnowledgeGraph::build(&vault_root, &cfg)?;
            let rendered = match format {
                VizFormat::Mermaid => render_mermaid(&graph, include_structural),
                VizFormat::Dot => render_dot(&graph, include_structural),
                VizFormat::Html => render_html(&graph, include_structural),
            };
            if let Some(out_path) = out {
                fs::write(&out_path, rendered)?;
                println!("Wrote graph visualization to {}", out_path.display());
            } else {
                print!("{rendered}");
            }
        }
        Commands::Subproject { action } => match action {
            SubprojectAction::Create { paths, all } => {
                let report = create_subprojects(&vault_root, &cfg, &paths, all)?;
                if !report.created.is_empty() {
                    println!("Created sub-projects: {}", report.created.join(", "));
                }
                if !report.already_subprojects.is_empty() {
                    println!(
                        "Already sub-projects (skipped): {}",
                        report.already_subprojects.join(", ")
                    );
                }
                if report.parent_updated {
                    println!("Adjusted parent shadow graph in {}", vault_root.display());
                }
            }
            SubprojectAction::Remove { paths } => {
                let report = remove_subprojects(&vault_root, &cfg, &paths)?;
                println!("Removed sub-projects: {}", report.removed.join(", "));
                if report.parent_updated {
                    println!("Merged back into parent shadow graph in {}", vault_root.display());
                }
            }
            SubprojectAction::List => {
                let subs = discover_subprojects(&vault_root, &cfg)?;
                if subs.is_empty() {
                    println!("No sub-projects found under {}", vault_root.display());
                } else {
                    println!("Sub-projects under {}:", vault_root.display());
                    for sp in &subs {
                        println!("  - {sp}");
                    }
                }
                if cfg.cross_project_links {
                    println!("Cross-project linking: all projects enabled");
                } else if !cfg.cross_project_groups.is_empty() {
                    println!("Cross-project linking groups:");
                    for g in &cfg.cross_project_groups {
                        println!("  - [{}]", g.join(", "));
                    }
                } else {
                    println!("Cross-project linking: disabled (isolated by default)");
                }
            }
        },
    }

    Ok(())
}

fn print_edge(dir: &str, peer: &str, kind: EdgeKind, weight: f64, stale: bool, reason: &str) {
    let kind_str = match kind {
        EdgeKind::Explicit => "explicit",
        EdgeKind::Shadow => "shadow",
        EdgeKind::Structural => "structural",
    };
    let stale_tag = if stale { " [STALE]" } else { "" };
    println!("  {dir} {peer}  [{kind_str}{stale_tag}, w={weight:.2}] ({reason})");
}
