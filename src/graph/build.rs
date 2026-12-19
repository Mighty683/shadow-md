use super::*;

impl KnowledgeGraph {
    /// Build the unified in-memory graph by merging:
    /// 1. Structural edges (folder + file/heading hierarchy)
    /// 2. Explicit user links parsed from `.md`
    /// 3. Shadow links loaded from `.shadow-md/**/*.json` (including nested sub-projects and `_cross.json`)
    pub fn build(vault_root: &Path, cfg: &Config) -> Result<Self> {
        let (all_files, all_shadows, all_subprojects) = load_aggregated_vault(vault_root, cfg)?;

        let mut nodes: BTreeMap<String, GraphNode> = BTreeMap::new();
        let mut edges: Vec<GraphEdge> = Vec::new();

        // Lookup indices for resolving wikilinks / markdown links
        let mut path_lower_to_path: HashMap<String, String> = HashMap::new();
        let mut stem_to_paths: HashMap<String, Vec<String>> = HashMap::new();
        let mut title_to_path: HashMap<String, String> = HashMap::new();
        let mut alias_to_path: HashMap<String, String> = HashMap::new();
        let mut folder_files: HashMap<String, Vec<String>> = HashMap::new();

        // 1. Register file + section nodes and structural containment edges
        for (rel_path, file) in &all_files {
            let (folder, file_name) = split_folder_and_name(rel_path);
            let stem = Path::new(file_name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            path_lower_to_path
                .entry(rel_path.to_lowercase())
                .or_insert_with(|| rel_path.clone());
            stem_to_paths
                .entry(stem)
                .or_default()
                .push(rel_path.clone());
            title_to_path
                .entry(file.title.to_lowercase())
                .or_insert_with(|| rel_path.clone());
            for alias in &file.aliases {
                alias_to_path
                    .entry(alias.to_lowercase())
                    .or_insert_with(|| rel_path.clone());
            }
            folder_files
                .entry(folder.to_string())
                .or_default()
                .push(rel_path.clone());

            let file_end_line = file
                .sections
                .iter()
                .map(|s| s.end_line)
                .max()
                .unwrap_or(1)
                .max(1);
            nodes.insert(
                rel_path.clone(),
                GraphNode {
                    id: rel_path.clone(),
                    rel_path: rel_path.clone(),
                    anchor: String::new(),
                    folder: folder.to_string(),
                    title: file.title.clone(),
                    kind: NodeKind::File,
                    level: 0,
                    start_line: 1,
                    end_line: file_end_line,
                },
            );

            for sec in &file.sections {
                if sec.anchor.is_empty() {
                    continue;
                }
                let node_id = ParsedFile::node_id(rel_path, &sec.anchor);
                nodes.insert(
                    node_id.clone(),
                    GraphNode {
                        id: node_id.clone(),
                        rel_path: rel_path.clone(),
                        anchor: sec.anchor.clone(),
                        folder: folder.to_string(),
                        title: sec.title.clone(),
                        kind: NodeKind::Section,
                        level: sec.level,
                        start_line: sec.start_line,
                        end_line: sec.end_line,
                    },
                );

                let parent_id = match &sec.parent_anchor {
                    Some(pa) => ParsedFile::node_id(rel_path, pa),
                    None => rel_path.clone(),
                };
                edges.push(GraphEdge {
                    from: parent_id,
                    to: node_id,
                    kind: EdgeKind::Structural,
                    weight: 0.40,
                    reason: "heading hierarchy".to_string(),
                    stale: false,
                });
            }
        }

        // Light structural edges between sibling files in the same folder (chained via hub/README or first file)
        for (folder, mut fpaths) in folder_files {
            if fpaths.len() < 2 {
                continue;
            }
            fpaths.sort();
            let hub = fpaths
                .iter()
                .find(|p| {
                    let lower = p.to_lowercase();
                    lower.ends_with("readme.md") || lower.ends_with("index.md")
                })
                .cloned()
                .unwrap_or_else(|| fpaths[0].clone());

            let label = if folder.is_empty() {
                "vault root sibling".to_string()
            } else {
                format!("folder sibling ({folder})")
            };
            for fp in &fpaths {
                if *fp != hub {
                    edges.push(GraphEdge {
                        from: hub.clone(),
                        to: fp.clone(),
                        kind: EdgeKind::Structural,
                        weight: 0.20,
                        reason: label.clone(),
                        stale: false,
                    });
                }
            }
        }

        // 2. Explicit user links parsed from .md files (also record unresolved links for `doctor`)
        let link_idx = LinkResolutionIndex {
            nodes: &nodes,
            path_lower_to_path: &path_lower_to_path,
            stem_to_paths: &stem_to_paths,
            title_to_path: &title_to_path,
            alias_to_path: &alias_to_path,
        };
        let mut unresolved_links: Vec<UnresolvedLink> = Vec::new();
        for (rel_path, file) in &all_files {
            let (src_folder, _) = split_folder_and_name(rel_path);
            for sec in &file.sections {
                let from_id = ParsedFile::node_id(rel_path, &sec.anchor);
                for link in &sec.explicit_links {
                    if let Some(resolved) = resolve_explicit_link(
                        src_folder,
                        rel_path,
                        &link.raw_target,
                        &link.kind,
                        &link_idx,
                    ) {
                        if resolved != from_id {
                            edges.push(GraphEdge {
                                from: from_id.clone(),
                                to: resolved,
                                kind: EdgeKind::Explicit,
                                weight: 1.0,
                                reason: format!("explicit link ({})", link.raw_target),
                                stale: false,
                            });
                        }
                    } else {
                        let suggestion = suggest_broken_link_target(&link.raw_target, &link_idx);
                        unresolved_links.push(UnresolvedLink {
                            from: from_id.clone(),
                            raw_target: link.raw_target.clone(),
                            kind: link.kind.clone(),
                            suggestion,
                        });
                    }
                }
            }
        }

        // 3. Shadow links loaded from mirrored .shadow-md/**/*.json, nested sub-projects, and _cross.json
        for (rel_path, file_shadow) in all_shadows {
            let current_file = all_files.get(&rel_path);
            for (anchor, sec_shadow) in file_shadow.sections {
                let from_id = ParsedFile::node_id(&rel_path, &anchor);
                let src_drifted = match current_file {
                    None => true,
                    Some(pf) => pf
                        .sections
                        .iter()
                        .find(|s| s.anchor == anchor)
                        .map(|s| s.hash != sec_shadow.hash)
                        .unwrap_or(true),
                };

                for slink in sec_shadow.links {
                    let target_missing = !nodes.contains_key(&slink.to);
                    let stale = src_drifted || target_missing;
                    edges.push(GraphEdge {
                        from: from_id.clone(),
                        to: slink.to,
                        kind: EdgeKind::Shadow,
                        weight: (slink.score * 0.75).max(0.05),
                        reason: slink.reason,
                        stale,
                    });
                }
            }
        }

        let mut outgoing: HashMap<String, Vec<usize>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, edge) in edges.iter().enumerate() {
            outgoing.entry(edge.from.clone()).or_default().push(idx);
            incoming.entry(edge.to.clone()).or_default().push(idx);
        }

        Ok(Self {
            nodes,
            edges,
            outgoing,
            incoming,
            files: all_files,
            subprojects: all_subprojects,
            unresolved_links,
        })
    }
}

struct LinkResolutionIndex<'a> {
    nodes: &'a BTreeMap<String, GraphNode>,
    path_lower_to_path: &'a HashMap<String, String>,
    stem_to_paths: &'a HashMap<String, Vec<String>>,
    title_to_path: &'a HashMap<String, String>,
    alias_to_path: &'a HashMap<String, String>,
}

fn suggest_broken_link_target(raw_target: &str, idx: &LinkResolutionIndex<'_>) -> Option<String> {
    let base = raw_target.split('#').next().unwrap_or(raw_target).trim();
    let q_tokens: HashSet<String> = tokenize_stemmed(base).into_iter().collect();
    if q_tokens.is_empty() {
        return None;
    }
    let mut best: Option<(f64, &str)> = None;
    let stem_candidates = idx
        .stem_to_paths
        .iter()
        .flat_map(|(stem, paths)| paths.iter().map(move |p| (stem.as_str(), p.as_str())));
    let title_candidates = idx
        .title_to_path
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()));
    let alias_candidates = idx
        .alias_to_path
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()));

    for (label, path) in stem_candidates
        .chain(title_candidates)
        .chain(alias_candidates)
    {
        let c_tokens: HashSet<String> = tokenize_stemmed(label).into_iter().collect();
        if c_tokens.is_empty() {
            continue;
        }
        let overlap = q_tokens.intersection(&c_tokens).count() as f64;
        if overlap == 0.0 {
            continue;
        }
        let jaccard = overlap / (q_tokens.len() + c_tokens.len()) as f64 * 2.0;
        if jaccard >= 0.5 {
            match best {
                Some((best_s, best_p))
                    if best_s > jaccard || (best_s == jaccard && best_p <= path) => {}
                _ => best = Some((jaccard, path)),
            }
        }
    }
    best.map(|(_, p)| p.to_string())
}

fn resolve_explicit_link(
    src_folder: &str,
    src_rel_path: &str,
    raw_target: &str,
    kind: &ExplicitLinkKind,
    idx: &LinkResolutionIndex<'_>,
) -> Option<String> {
    let (raw_file, raw_anchor) = match raw_target.split_once('#') {
        Some((f, a)) => (f.trim(), Some(a.trim())),
        None => (raw_target.trim(), None),
    };

    let target_file = if raw_file.is_empty() {
        src_rel_path.to_string()
    } else {
        let decoded = percent_decode(raw_file);
        match kind {
            ExplicitLinkKind::Markdown => {
                let combined = if src_folder.is_empty() {
                    decoded
                } else {
                    format!("{src_folder}/{decoded}")
                };
                let normalized = normalize_joined_path(&combined);
                if idx.nodes.contains_key(&normalized) {
                    normalized
                } else if let Some(p) = idx.path_lower_to_path.get(&normalized.to_lowercase()) {
                    p.clone()
                } else {
                    normalized
                }
            }
            ExplicitLinkKind::Wikilink => {
                let lower = decoded.to_lowercase();
                let with_md = if lower.ends_with(".md") {
                    decoded
                } else {
                    format!("{decoded}.md")
                };
                let with_md_lower = with_md.to_lowercase();
                if idx.nodes.contains_key(&with_md) {
                    with_md
                } else if let Some(p) = idx.path_lower_to_path.get(&with_md_lower) {
                    p.clone()
                } else if let Some(paths) = idx.stem_to_paths.get(&lower) {
                    // Prefer a sibling in the same folder when multiple files share a stem
                    paths
                        .iter()
                        .find(|p| split_folder_and_name(p).0 == src_folder)
                        .unwrap_or(&paths[0])
                        .clone()
                } else if let Some(p) = idx.title_to_path.get(&lower) {
                    p.clone()
                } else {
                    idx.alias_to_path.get(&lower)?.clone()
                }
            }
        }
    };

    if !idx.nodes.contains_key(&target_file) {
        return None;
    }

    if let Some(anchor_raw) = raw_anchor
        && !anchor_raw.is_empty()
    {
        let slug = slugify(anchor_raw);
        let exact = format!("{target_file}#{slug}");
        if idx.nodes.contains_key(&exact) {
            return Some(exact);
        }
        // Fallback: match any nested breadcrumb in this file ending in "/<slug>"
        let suffix = format!("/{slug}");
        let prefix = format!("{target_file}#");
        for (id, _) in idx
            .nodes
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
        {
            if id.ends_with(&suffix) {
                return Some(id.clone());
            }
        }
        return None;
    }

    Some(target_file)
}

fn normalize_joined_path(path: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack.join("/")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Files, shadow-link entries, and sub-project names loaded across a vault and
/// its nested sub-projects (see `load_aggregated_vault`).
type AggregatedVault = (
    BTreeMap<String, ParsedFile>,
    Vec<(String, FileShadow)>,
    Vec<String>,
);

/// Recursively load all parsed files and shadow link entries across `vault_root`,
/// its discovered nested sub-projects, and any parent-level `_cross.json` links.
/// All returned file paths and shadow link targets are normalized relative to `vault_root`.
fn load_aggregated_vault(vault_root: &Path, cfg: &Config) -> Result<AggregatedVault> {
    let subprojects = discover_subprojects(vault_root, cfg)?;
    let mut files = load_or_build_cache(vault_root, cfg)?.files;
    let mut shadows: Vec<(String, FileShadow)> = Vec::new();
    let mut all_subprojects: Vec<String> = Vec::new();

    // 1. Own mirrored folder shadows (excluding any stale files from folders now owned by sub-projects)
    for (folder, folder_shadow) in load_all_folder_shadows(vault_root)? {
        if subprojects
            .iter()
            .any(|sp| path_is_in_subproject(&folder, sp))
        {
            continue;
        }
        for (file_name, file_shadow) in folder_shadow.files {
            let rel_path = if folder.is_empty() {
                file_name
            } else {
                format!("{folder}/{file_name}")
            };
            shadows.push((rel_path, file_shadow));
        }
    }

    // 2. Parent-level cross-project shadow links (_cross.json)
    let cross_shadow = load_cross_shadow(vault_root)?;
    for (rel_path, file_shadow) in cross_shadow.files {
        shadows.push((rel_path, file_shadow));
    }

    // 3. Recursively aggregate each direct sub-project, prefixing its paths with "<sp>/"
    for sp in subprojects {
        all_subprojects.push(sp.clone());
        let sp_root = vault_root.join(&sp);
        let sp_cfg = Config::load_or_default(&sp_root)?;
        let (sp_files, sp_shadows, nested_subprojects) = load_aggregated_vault(&sp_root, &sp_cfg)?;

        for nested in nested_subprojects {
            all_subprojects.push(format!("{sp}/{nested}"));
        }

        for (rel, mut pf) in sp_files {
            let prefixed = format!("{sp}/{rel}");
            pf.rel_path = prefixed.clone();
            files.insert(prefixed, pf);
        }

        for (rel, mut fshadow) in sp_shadows {
            let prefixed_src = format!("{sp}/{rel}");
            for sec_shadow in fshadow.sections.values_mut() {
                for slink in &mut sec_shadow.links {
                    slink.to = format!("{sp}/{}", slink.to);
                }
            }
            shadows.push((prefixed_src, fshadow));
        }
    }

    all_subprojects.sort();
    all_subprojects.dedup();
    Ok((files, shadows, all_subprojects))
}
