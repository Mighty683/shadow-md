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

pub fn render_dot(graph: &KnowledgeGraph, include_structural: bool) -> String {
    let mut out = String::from("digraph shadow_md {\n  rankdir=LR;\n  node [shape=box, fontname=\"sans-serif\"];\n");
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

/// Self-contained single-file interactive HTML graph viewer (Material Design 3 Expressive, zero CDN deps).
pub fn render_html(graph: &KnowledgeGraph, _include_structural: bool) -> String {
    let nodes_json = serde_json::to_string(&graph.nodes.values().collect::<Vec<_>>())
        .unwrap_or_else(|_| "[]".to_string());

    let edges_json = serde_json::to_string(&graph.edges)
        .unwrap_or_else(|_| "[]".to_string());

    let subprojects_json = serde_json::to_string(&graph.subprojects)
        .unwrap_or_else(|_| "[]".to_string());

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>shadow-md Graph</title>
<style>
  :root {{
    /* Material Design 3 Expressive Dark Tonal Tokens */
    --md-surface: #111318;
    --md-surface-container-low: #191c23;
    --md-surface-container: #1f222b;
    --md-surface-container-high: #272b36;
    --md-surface-container-highest: #313644;
    --md-on-surface: #e4e6f0;
    --md-on-surface-variant: #a6abbe;
    --md-outline: #44495a;
    --md-outline-variant: #2f3340;
    --md-primary: #adc6ff;
    --md-on-primary: #102b5c;
    --md-primary-container: #2b4478;
    --md-on-primary-container: #d8e2ff;
    --md-secondary-container: #384159;
    --md-on-secondary-container: #dbe2f9;
    --md-tertiary-container: #50375e;
    --md-on-tertiary-container: #f5d9ff;
    /* M3 Expressive Spring Easings */
    --md-spring-spatial: cubic-bezier(0.34, 1.48, 0.64, 1);
    --md-spring-effects: cubic-bezier(0.2, 0.0, 0.0, 1.0);
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: "Inter", "Roboto", system-ui, -apple-system, sans-serif;
    background: var(--md-surface);
    color: var(--md-on-surface);
    overflow: hidden;
    user-select: none;
    -webkit-font-smoothing: antialiased;
  }}

  /* Floating M3 Expressive Dock */
  #bar {{
    position: fixed; top: 16px; left: 50%; transform: translateX(-50%); z-index: 10;
    background: rgba(31, 34, 43, 0.90);
    backdrop-filter: blur(18px) saturate(140%);
    padding: 8px 12px;
    border-radius: 999px;
    display: flex; flex-wrap: nowrap; gap: 10px; align-items: center;
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.50), 0 1px 0 rgba(255, 255, 255, 0.05) inset;
    border: 1px solid var(--md-outline-variant);
    max-width: calc(100vw - 32px);
    overflow-x: auto;
    transition: box-shadow 260ms var(--md-spring-effects);
  }}
  .brand {{
    display: flex; align-items: center; gap: 7px;
    padding: 0 8px 0 6px;
    font-weight: 700; font-size: 13.5px; letter-spacing: -0.01em;
    color: var(--md-on-surface); white-space: nowrap;
  }}
  .brand-dot {{
    width: 10px; height: 10px; border-radius: 4px;
    background: linear-gradient(135deg, var(--md-primary), #d8a8f0);
    box-shadow: 0 0 12px rgba(173, 198, 255, 0.5);
  }}
  .divider {{
    width: 1px; height: 22px; background: var(--md-outline-variant); flex-shrink: 0;
  }}

  /* M3 Expressive Segmented Pill Group */
  .seg {{
    display: inline-flex; align-items: center;
    background: var(--md-surface-container-low);
    padding: 3px; border-radius: 999px;
    border: 1px solid var(--md-outline-variant);
    gap: 2px; flex-shrink: 0;
  }}
  .seg button {{
    border: none; background: transparent; color: var(--md-on-surface-variant);
    padding: 5px 12px; border-radius: 999px;
    font-size: 12px; font-weight: 600; cursor: pointer;
    transition: background-color 220ms var(--md-spring-effects),
                color 220ms var(--md-spring-effects),
                transform 320ms var(--md-spring-spatial);
  }}
  .seg button:hover {{ color: var(--md-on-surface); background: rgba(255, 255, 255, 0.05); }}
  .seg button:active {{ transform: scale(0.94); }}
  .seg button.active {{
    background: var(--md-primary-container);
    color: var(--md-on-primary-container);
    box-shadow: 0 2px 8px rgba(16, 43, 92, 0.45);
  }}

  /* Tonal Pill Select & Search */
  .pill-select {{
    appearance: none;
    background: var(--md-surface-container-high);
    color: var(--md-on-surface);
    border: 1px solid var(--md-outline-variant);
    padding: 6px 26px 6px 12px;
    border-radius: 999px;
    font-size: 12px; font-weight: 500; cursor: pointer;
    background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 24 24' fill='none' stroke='%23a6abbe' stroke-width='2.5' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpolyline points='6 9 12 15 18 9'%3E%3C/polyline%3E%3C/svg%3E");
    background-repeat: no-repeat; background-position: right 9px center;
    max-width: 190px; text-overflow: ellipsis;
    transition: border-color 180ms var(--md-spring-effects), background-color 180ms var(--md-spring-effects);
  }}
  .pill-select:hover {{ border-color: var(--md-outline); background-color: var(--md-surface-container-highest); }}
  .pill-select:focus {{ outline: none; border-color: var(--md-primary); }}

  .search-wrap {{
    position: relative; display: flex; align-items: center;
  }}
  .search-wrap svg {{
    position: absolute; left: 10px; pointer-events: none; color: var(--md-on-surface-variant);
  }}
  #search {{
    background: var(--md-surface-container-low);
    border: 1px solid var(--md-outline-variant);
    color: var(--md-on-surface);
    padding: 6px 12px 6px 30px;
    border-radius: 999px; font-size: 12px; width: 155px;
    transition: width 320ms var(--md-spring-spatial), border-color 180ms var(--md-spring-effects), background-color 180ms var(--md-spring-effects);
  }}
  #search:focus {{
    outline: none; width: 210px;
    border-color: var(--md-primary);
    background: var(--md-surface-container-high);
  }}

  .chip-btn {{
    display: inline-flex; align-items: center; gap: 6px;
    border: 1px solid var(--md-outline-variant);
    background: var(--md-surface-container-low);
    color: var(--md-on-surface-variant);
    padding: 6px 12px; border-radius: 999px;
    font-size: 12px; font-weight: 600; cursor: pointer; white-space: nowrap;
    transition: background-color 200ms var(--md-spring-effects),
                color 200ms var(--md-spring-effects),
                border-color 200ms var(--md-spring-effects),
                transform 300ms var(--md-spring-spatial);
  }}
  .chip-btn:hover {{ color: var(--md-on-surface); border-color: var(--md-outline); }}
  .chip-btn:active {{ transform: scale(0.95); }}
  .chip-btn.active {{
    background: var(--md-primary-container);
    color: var(--md-on-primary-container);
    border-color: rgba(173, 198, 255, 0.45);
  }}

  .tonal-btn {{
    border: none;
    background: var(--md-secondary-container);
    color: var(--md-on-secondary-container);
    padding: 6px 13px; border-radius: 999px;
    font-size: 12px; font-weight: 600; cursor: pointer; white-space: nowrap;
    transition: transform 320ms var(--md-spring-spatial), background-color 180ms var(--md-spring-effects);
  }}
  .tonal-btn:hover {{ background: #46516e; transform: translateY(-1px); }}
  .tonal-btn:active {{ transform: scale(0.95); }}

  #headerDepthWrap {{ display: none; align-items: center; }}

  /* Searchable Folder Dropdown Trigger & Popover */
  .folder-trigger {{
    display: inline-flex; align-items: center; gap: 6px;
    background: var(--md-surface-container-high);
    color: var(--md-on-surface);
    border: 1px solid var(--md-outline-variant);
    padding: 6px 12px; border-radius: 999px;
    font-size: 12px; font-weight: 500; cursor: pointer;
    max-width: 210px; white-space: nowrap; flex-shrink: 0;
    transition: border-color 180ms var(--md-spring-effects), background-color 180ms var(--md-spring-effects);
  }}
  .folder-trigger:hover {{ border-color: var(--md-outline); background-color: var(--md-surface-container-highest); }}
  .folder-trigger.is-project {{
    border-color: rgba(245, 194, 107, 0.55);
    color: #ffe3a8;
    background: rgba(245, 194, 107, 0.12);
  }}
  .folder-trigger-label {{
    overflow: hidden; text-overflow: ellipsis; max-width: 155px;
  }}
  .folder-trigger svg {{ flex-shrink: 0; color: var(--md-on-surface-variant); transition: transform 180ms ease; }}
  .folder-trigger.open svg {{ transform: rotate(180deg); }}

  #folderDropdown {{
    display: none;
    position: fixed; z-index: 50;
    width: 290px; max-height: 340px;
    background: rgba(27, 30, 39, 0.97);
    backdrop-filter: blur(20px) saturate(140%);
    border: 1px solid var(--md-outline);
    border-radius: 16px;
    box-shadow: 0 14px 40px rgba(0, 0, 0, 0.62);
    padding: 8px;
    flex-direction: column; gap: 6px;
  }}
  #folderDropdown.open {{ display: flex; }}
  .folder-search-box {{
    position: relative; display: flex; align-items: center;
  }}
  .folder-search-box svg {{
    position: absolute; left: 10px; color: var(--md-on-surface-variant); pointer-events: none;
  }}
  #folderSearchInput {{
    width: 100%;
    background: var(--md-surface-container-low);
    border: 1px solid var(--md-outline-variant);
    color: var(--md-on-surface);
    padding: 7px 10px 7px 30px;
    border-radius: 10px; font-size: 12px;
  }}
  #folderSearchInput:focus {{ outline: none; border-color: var(--md-primary); }}
  #folderOptions {{
    overflow-y: auto; max-height: 270px;
    display: flex; flex-direction: column; gap: 2px;
  }}
  .folder-opt {{
    display: flex; align-items: center; justify-content: space-between; gap: 8px;
    padding: 7px 10px; border-radius: 10px;
    font-size: 12px; color: var(--md-on-surface);
    cursor: pointer; border: 1px solid transparent;
    transition: background-color 140ms ease, border-color 140ms ease;
  }}
  .folder-opt:hover {{ background: rgba(255, 255, 255, 0.06); }}
  .folder-opt.selected {{
    background: var(--md-primary-container);
    color: var(--md-on-primary-container);
    font-weight: 600;
  }}
  .folder-opt.is-project {{
    border-color: rgba(245, 194, 107, 0.22);
    background: rgba(245, 194, 107, 0.06);
  }}
  .folder-opt.is-project:hover {{ background: rgba(245, 194, 107, 0.14); }}
  .folder-opt.is-project.selected {{
    background: rgba(245, 194, 107, 0.24);
    border-color: rgba(245, 194, 107, 0.65);
    color: #ffebc2;
  }}
  .folder-opt-name {{
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
  }}
  .proj-badge {{
    font-size: 9.5px; font-weight: 700; letter-spacing: 0.04em;
    padding: 2px 6px; border-radius: 999px; flex-shrink: 0;
    background: rgba(245, 194, 107, 0.18);
    color: #ffd584;
    border: 1px solid rgba(245, 194, 107, 0.45);
  }}
  .folder-empty {{
    padding: 12px 10px; font-size: 12px; color: var(--md-on-surface-variant); text-align: center;
  }}

  /* Floating Quick Project Selector Bar */
  #projectBar {{
    display: none;
    position: fixed; top: 68px; left: 50%; transform: translateX(-50%); z-index: 9;
    background: rgba(25, 28, 35, 0.88);
    backdrop-filter: blur(16px) saturate(135%);
    padding: 5px 10px; border-radius: 999px;
    border: 1px solid rgba(245, 194, 107, 0.28);
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.42);
    align-items: center; gap: 6px;
    max-width: calc(100vw - 32px);
    overflow-x: auto;
  }}
  #projectBar.visible {{ display: flex; }}
  .proj-bar-label {{
    font-size: 11px; font-weight: 700; letter-spacing: 0.03em; text-transform: uppercase;
    color: #f5c26b; padding: 0 4px 0 6px; white-space: nowrap;
  }}
  .proj-chip {{
    display: inline-flex; align-items: center; gap: 5px;
    border: 1px solid rgba(245, 194, 107, 0.28);
    background: rgba(245, 194, 107, 0.07);
    color: #e6d5b3;
    padding: 4px 11px; border-radius: 999px;
    font-size: 11.5px; font-weight: 600; cursor: pointer; white-space: nowrap;
    transition: background-color 180ms ease, border-color 180ms ease, color 180ms ease, transform 240ms var(--md-spring-spatial);
  }}
  .proj-chip:hover {{
    background: rgba(245, 194, 107, 0.16);
    border-color: rgba(245, 194, 107, 0.55);
    color: #fff2d6;
  }}
  .proj-chip:active {{ transform: scale(0.95); }}
  .proj-chip.active {{
    background: rgba(245, 194, 107, 0.28);
    border-color: #f5c26b;
    color: #fff5e0;
    box-shadow: 0 2px 10px rgba(245, 194, 107, 0.28);
  }}
  .proj-chip.all-chip {{
    border-color: var(--md-outline-variant);
    background: var(--md-surface-container-low);
    color: var(--md-on-surface-variant);
  }}
  .proj-chip.all-chip.active {{
    background: var(--md-primary-container);
    border-color: rgba(173, 198, 255, 0.55);
    color: var(--md-on-primary-container);
    box-shadow: 0 2px 8px rgba(16, 43, 92, 0.45);
  }}

  /* Floating Bottom-Left M3 Expressive Inspector Card */
  #infoCard {{
    position: fixed; bottom: 18px; left: 18px; z-index: 10;
    background: rgba(31, 34, 43, 0.92);
    backdrop-filter: blur(18px);
    padding: 12px 16px; border-radius: 20px;
    max-width: 460px; min-width: 240px;
    border: 1px solid var(--md-outline-variant);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.45);
    transition: transform 340ms var(--md-spring-spatial), opacity 220ms var(--md-spring-effects);
  }}
  #infoTitle {{ font-size: 13px; font-weight: 700; color: var(--md-on-surface); word-break: break-word; }}
  #infoMeta {{ font-size: 12px; color: var(--md-on-surface-variant); margin-top: 3px; }}
  #infoActions {{ margin-top: 8px; display: none; gap: 8px; }}
  #statsPill {{
    position: fixed; bottom: 18px; right: 18px; z-index: 10;
    background: rgba(31, 34, 43, 0.88);
    backdrop-filter: blur(14px);
    padding: 7px 14px; border-radius: 999px;
    font-size: 11.5px; font-weight: 600; color: var(--md-on-surface-variant);
    border: 1px solid var(--md-outline-variant);
  }}

  canvas {{ display: block; width: 100vw; height: 100vh; cursor: grab; }}
  canvas:active {{ cursor: grabbing; }}
</style>
</head>
<body>
<div id="bar">
  <div class="brand"><span class="brand-dot"></span>shadow-md</div>
  <div class="divider"></div>
  <div class="seg" id="levelSeg" role="group" aria-label="Graph level">
    <button data-val="file" class="active">File</button>
    <button data-val="header">Header</button>
  </div>
  <div id="headerDepthWrap">
    <select id="headerDepth" class="pill-select" title="Max heading depth">
      <option value="1">H1</option>
      <option value="2" selected>H1–H2</option>
      <option value="3">H1–H3</option>
      <option value="4">H1–H4</option>
      <option value="5">H1–H5</option>
      <option value="6">H1–H6</option>
    </select>
  </div>
  <div class="seg" id="styleSeg" role="group" aria-label="Node style">
    <button data-val="box" class="active">Rectangles</button>
    <button data-val="dot">Dots</button>
  </div>
  <div class="seg" id="layoutSeg" role="group" aria-label="Layout algorithm">
    <button data-val="clustered" class="active">Clustered</button>
    <button data-val="columns">Columns</button>
  </div>
  <button id="groupFoldersBtn" class="chip-btn active" title="Group nodes inside visible folder boundaries">✓ Group by folder</button>
  <button id="folderTrigger" class="folder-trigger" type="button" title="Filter connections by folder">
    <span class="folder-trigger-label" id="folderTriggerLabel">All folders</span>
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"/></svg>
  </button>
  <div class="search-wrap">
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>
    <input id="search" placeholder="Search nodes..." />
  </div>
  <button id="resetView" class="tonal-btn" title="Fit graph to screen">Reset</button>
</div>

<div id="projectBar" role="group" aria-label="Quick project selector"></div>

<div id="folderDropdown" role="listbox" aria-label="Folder filter">
  <div class="folder-search-box">
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>
    <input id="folderSearchInput" type="text" placeholder="Search folders &amp; projects..." autocomplete="off" />
  </div>
  <div id="folderOptions"></div>
</div>

<div id="infoCard">
  <div id="infoTitle">Explore your note graph</div>
  <div id="infoMeta">Drag to pan · Scroll to zoom · Click a node to pin &amp; focus its folder</div>
  <div id="infoActions">
    <button id="focusFolderBtn" class="tonal-btn">Filter this folder</button>
    <button id="clearPinBtn" class="tonal-btn" style="background:var(--md-surface-container-highest);">Clear</button>
  </div>
</div>
<div id="statsPill"></div>

<canvas id="c"></canvas>
<script>
const rawNodes = {nodes_json};
const rawEdges = {edges_json};
const subprojects = {subprojects_json};
const subprojectSet = new Set(subprojects);

const canvas = document.getElementById('c');
const ctx = canvas.getContext('2d');
const infoTitle = document.getElementById('infoTitle');
const infoMeta = document.getElementById('infoMeta');
const infoActions = document.getElementById('infoActions');
const focusFolderBtn = document.getElementById('focusFolderBtn');
const clearPinBtn = document.getElementById('clearPinBtn');
const statsPill = document.getElementById('statsPill');
const levelSeg = document.getElementById('levelSeg');
const styleSeg = document.getElementById('styleSeg');
const layoutSeg = document.getElementById('layoutSeg');
const groupFoldersBtn = document.getElementById('groupFoldersBtn');
const headerDepthWrap = document.getElementById('headerDepthWrap');
const headerDepthSelect = document.getElementById('headerDepth');
const folderTrigger = document.getElementById('folderTrigger');
const folderTriggerLabel = document.getElementById('folderTriggerLabel');
const folderDropdown = document.getElementById('folderDropdown');
const folderSearchInput = document.getElementById('folderSearchInput');
const folderOptions = document.getElementById('folderOptions');
const projectBar = document.getElementById('projectBar');
const searchInput = document.getElementById('search');
const resetBtn = document.getElementById('resetView');

let currentLevel = 'file';
let currentStyle = 'box';
let currentLayout = 'clustered';
let groupByFolder = true;
let selectedFolder = '';

function resize() {{
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.floor(window.innerWidth * dpr);
  canvas.height = Math.floor(window.innerHeight * dpr);
  canvas.style.width = window.innerWidth + 'px';
  canvas.style.height = window.innerHeight + 'px';
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  draw();
}}
window.addEventListener('resize', resize);

// Index raw nodes & collect folder prefixes
const rawById = new Map(rawNodes.map(n => [n.id, n]));
const folderSet = new Set();
for (const n of rawNodes) {{
  if (n.folder) {{
    const parts = n.folder.split('/');
    for (let i = 1; i <= parts.length; i++) {{
      folderSet.add(parts.slice(0, i).join('/'));
    }}
  }} else {{
    folderSet.add('(root)');
  }}
}}
const allFolderNames = Array.from(folderSet).sort((a, b) => a.localeCompare(b));

function renderFolderOptions(filterText = '') {{
  const q = filterText.trim().toLowerCase();
  folderOptions.innerHTML = '';

  const items = [];
  if (!q || 'all folders'.includes(q)) {{
    items.push({{ value: '', label: 'All folders', isProject: false }});
  }}
  for (const f of allFolderNames) {{
    const isProj = subprojectSet.has(f);
    if (!q || f.toLowerCase().includes(q) || (isProj && 'project'.includes(q))) {{
      items.push({{ value: f, label: f, isProject: isProj }});
    }}
  }}

  if (items.length === 0) {{
    const empty = document.createElement('div');
    empty.className = 'folder-empty';
    empty.textContent = 'No matching folders';
    folderOptions.appendChild(empty);
    return;
  }}

  for (const item of items) {{
    const el = document.createElement('div');
    el.className = 'folder-opt' + (item.isProject ? ' is-project' : '') + (selectedFolder === item.value ? ' selected' : '');
    el.dataset.val = item.value;
    const nameSpan = document.createElement('span');
    nameSpan.className = 'folder-opt-name';
    nameSpan.textContent = (item.isProject ? '◆ ' : '') + item.label;
    el.appendChild(nameSpan);
    if (item.isProject) {{
      const badge = document.createElement('span');
      badge.className = 'proj-badge';
      badge.textContent = 'PROJECT';
      el.appendChild(badge);
    }}
    el.addEventListener('click', () => {{
      setSelectedFolder(item.value, true);
      closeFolderDropdown();
    }});
    folderOptions.appendChild(el);
  }}
}}

function positionFolderDropdown() {{
  const rect = folderTrigger.getBoundingClientRect();
  const dropW = 290;
  let left = rect.left;
  if (left + dropW > window.innerWidth - 12) {{
    left = Math.max(12, window.innerWidth - dropW - 12);
  }}
  folderDropdown.style.left = left + 'px';
  folderDropdown.style.top = (rect.bottom + 8) + 'px';
}}

function openFolderDropdown() {{
  positionFolderDropdown();
  folderDropdown.classList.add('open');
  folderTrigger.classList.add('open');
  folderSearchInput.value = '';
  renderFolderOptions('');
  setTimeout(() => folderSearchInput.focus(), 10);
}}

function closeFolderDropdown() {{
  folderDropdown.classList.remove('open');
  folderTrigger.classList.remove('open');
}}

function updateFolderControlsUI() {{
  const isProj = selectedFolder && subprojectSet.has(selectedFolder);
  folderTriggerLabel.textContent = selectedFolder ? (isProj ? '◆ ' + selectedFolder : selectedFolder) : 'All folders';
  folderTrigger.classList.toggle('is-project', Boolean(isProj));
  for (const chip of projectBar.querySelectorAll('.proj-chip')) {{
    const val = chip.dataset.val || '';
    chip.classList.toggle('active', selectedFolder === val);
  }}
}}

function setSelectedFolder(val, animate = true) {{
  selectedFolder = val || '';
  updateFolderControlsUI();
  rebuildView(animate);
}}

// Build Quick Project Selector bar when sub-projects exist
if (subprojects.length > 0) {{
  projectBar.classList.add('visible');
  const lbl = document.createElement('span');
  lbl.className = 'proj-bar-label';
  lbl.textContent = 'Projects';
  projectBar.appendChild(lbl);

  const allBtn = document.createElement('button');
  allBtn.className = 'proj-chip all-chip active';
  allBtn.dataset.val = '';
  allBtn.textContent = 'All';
  allBtn.addEventListener('click', () => setSelectedFolder('', true));
  projectBar.appendChild(allBtn);

  for (const sp of subprojects) {{
    const btn = document.createElement('button');
    btn.className = 'proj-chip';
    btn.dataset.val = sp;
    btn.textContent = '◆ ' + sp;
    btn.title = `Focus sub-project: ${{sp}}`;
    btn.addEventListener('click', () => {{
      setSelectedFolder(selectedFolder === sp ? '' : sp, true);
    }});
    projectBar.appendChild(btn);
  }}
}}
updateFolderControlsUI();

const structuralParent = new Map();
for (const e of rawEdges) {{
  if (e.kind === 'structural' && e.reason === 'heading hierarchy') {{
    structuralParent.set(e.to, e.from);
  }}
}}

function normFolder(f) {{ return f && f.length > 0 ? f : '(root)'; }}
function matchesFolderFilter(folder, selected) {{
  if (!selected) return true;
  if (selected === '(root)') return folder === '(root)';
  return folder === selected || folder.startsWith(selected + '/');
}}

function shortLabel(node, level) {{
  if (level === 'folder') return node.id;
  if (level === 'file' || node.kind === 'file') {{
    const parts = node.id.split('/');
    return parts[parts.length - 1].replace(/\.md$/i, '');
  }}
  return '#' + node.title;
}}

function roundRectPath(ctx, x, y, w, h, r) {{
  const rad = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + rad, y);
  ctx.lineTo(x + w - rad, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + rad);
  ctx.lineTo(x + w, y + h - rad);
  ctx.quadraticCurveTo(x + w, y + h, x + w - rad, y + h);
  ctx.lineTo(x + rad, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - rad);
  ctx.lineTo(x, y + rad);
  ctx.quadraticCurveTo(x, y, x + rad, y);
  ctx.closePath();
}}

let viewNodes = [];
let viewEdges = [];
let byId = new Map();

// M3 Expressive spring-driven camera state
let camX = 0, camY = 0, camScale = 1;
let targetCamX = 0, targetCamY = 0, targetCamScale = 1;
let camVX = 0, camVY = 0, camVS = 0;
let camSpringActive = false;

let alpha = 0;
let rafId = null;
let candidateDragNode = null;
let draggingNode = null;
let dragMoved = false;
let downX = 0, downY = 0;
let panning = false;
let panStartX = 0, panStartY = 0;
let hovered = null;
let pinned = null;
let query = '';

function rollUpNodeId(rawId, level, maxDepth) {{
  const n = rawById.get(rawId);
  if (!n) return null;
  if (level === 'folder') return normFolder(n.folder);
  if (level === 'file') return n.rel_path;
  let curr = n;
  while (curr && curr.kind === 'section' && curr.level > maxDepth) {{
    const pId = structuralParent.get(curr.id);
    curr = pId ? rawById.get(pId) : rawById.get(curr.rel_path);
  }}
  return curr ? curr.id : n.rel_path;
}}

function updateInspector() {{
  const active = pinned || hovered;
  if (!active) {{
    infoTitle.textContent = 'Explore your note graph';
    infoMeta.textContent = 'Drag to pan · Scroll to zoom · Click a node to pin & focus its folder';
    infoActions.style.display = 'none';
    return;
  }}
  const relCount = viewEdges.filter(ed => ed.from === active.id || ed.to === active.id).length;
  infoTitle.textContent = active.id;
  infoMeta.textContent = `${{active.title}} · ${{relCount}} connection(s)${{active.inSelectedFolder ? '' : ' · outside selected folder'}}`;
  if (pinned) {{
    infoActions.style.display = 'flex';
    focusFolderBtn.textContent = selectedFolder === active.folder ? 'Show all folders' : `Filter: ${{active.folder}}`;
  }} else {{
    infoActions.style.display = 'none';
  }}
}}

function rebuildView(animateCamera = true) {{
  const level = currentLevel;
  const maxDepth = parseInt(headerDepthSelect.value, 10);
  headerDepthWrap.style.display = level === 'header' ? 'flex' : 'none';
  pinned = null;
  hovered = null;

  const nodeMap = new Map();
  if (level === 'folder') {{
    const fileCounts = new Map();
    for (const n of rawNodes) {{
      if (n.kind === 'file') {{
        const f = normFolder(n.folder);
        fileCounts.set(f, (fileCounts.get(f) || 0) + 1);
      }}
    }}
    for (const [f, count] of fileCounts.entries()) {{
      nodeMap.set(f, {{ id: f, folder: f, title: `${{count}} files`, kind: 'folder', level: 0, count }});
    }}
  }} else if (level === 'file') {{
    for (const n of rawNodes) {{
      if (n.kind === 'file') {{
        nodeMap.set(n.id, {{ id: n.id, folder: normFolder(n.folder), title: n.title, kind: 'file', level: 0 }});
      }}
    }}
  }} else {{
    for (const n of rawNodes) {{
      if (n.kind === 'file' || n.level <= maxDepth) {{
        nodeMap.set(n.id, {{ id: n.id, folder: normFolder(n.folder), title: n.title, kind: n.kind, level: n.level }});
      }}
    }}
  }}

  const edgeMap = new Map();
  for (const e of rawEdges) {{
    const isHeadingTree = e.kind === 'structural' && e.reason === 'heading hierarchy';
    if (e.kind === 'structural' && !(level === 'header' && isHeadingTree)) continue;
    const a = rollUpNodeId(e.from, level, maxDepth);
    const b = rollUpNodeId(e.to, level, maxDepth);
    if (!a || !b || a === b) continue;
    if (!nodeMap.has(a) || !nodeMap.has(b)) continue;

    const key = a < b ? `${{a}}||${{b}}` : `${{b}}||${{a}}`;
    const existing = edgeMap.get(key);
    if (existing) {{
      existing.count += 1;
      existing.weight = Math.max(existing.weight, e.weight);
      if (!isHeadingTree) existing.structural = false;
    }} else {{
      edgeMap.set(key, {{ from: a, to: b, weight: e.weight, count: 1, structural: isHeadingTree }});
    }}
  }}

  let allEdges = Array.from(edgeMap.values());
  let allNodes = Array.from(nodeMap.values());

  if (selectedFolder) {{
    const inFolder = new Set(allNodes.filter(n => matchesFolderFilter(n.folder, selectedFolder)).map(n => n.id));
    allEdges = allEdges.filter(e => inFolder.has(e.from) || inFolder.has(e.to));
    const keepIds = new Set(inFolder);
    for (const e of allEdges) {{ keepIds.add(e.from); keepIds.add(e.to); }}
    allNodes = allNodes.filter(n => keepIds.has(n.id));
    for (const n of allNodes) n.inSelectedFolder = inFolder.has(n.id);
  }} else {{
    for (const n of allNodes) n.inSelectedFolder = true;
  }}

  ctx.font = '600 12px "Inter", "Roboto", system-ui, sans-serif';
  allNodes.sort((a, b) => a.id.localeCompare(b.id));
  viewNodes = allNodes.map((n) => {{
    const label = shortLabel(n, level);
    const tw = ctx.measureText(label).width;
    const w = Math.max(66, Math.ceil(tw) + 26);
    const h = n.kind === 'folder' ? 32 : n.kind === 'file' ? 28 : 24;
    return {{
      ...n,
      label, w, h,
      x: 0, y: 0,
      vx: 0, vy: 0, deg: 0,
      scaleAnim: 1.0, scaleVel: 0.0
    }};
  }});

  byId = new Map(viewNodes.map(n => [n.id, n]));
  viewEdges = allEdges.filter(e => byId.has(e.from) && byId.has(e.to));
  for (const e of viewEdges) {{
    byId.get(e.from).deg += 1;
    byId.get(e.to).deg += 1;
  }}

  if (groupByFolder) {{
    layoutGroupedByFolder();
  }} else if (currentLayout === 'columns') {{
    layoutColumns();
  }} else {{
    layoutClusteredRadial();
  }}
  alpha = 0;

  fitToScreen(animateCamera);
  statsPill.textContent = `${{viewNodes.length}} nodes · ${{viewEdges.length}} links`;
  updateInspector();
  draw();
}}

let folderTreeRoots = [];

function buildFolderTree(nodes) {{
  const rootMap = new Map();

  function getOrCreate(path) {{
    if (path === '(root)') {{
      if (!rootMap.has('(root)')) {{
        rootMap.set('(root)', {{ path: '(root)', name: '(root)', depth: 0, directNodes: [], children: new Map(), childList: [] }});
      }}
      return rootMap.get('(root)');
    }}
    const parts = path.split('/');
    let currMap = rootMap;
    let currNode = null;
    for (let i = 0; i < parts.length; i++) {{
      const part = parts[i];
      const fullPath = parts.slice(0, i + 1).join('/');
      if (!currMap.has(part)) {{
        currMap.set(part, {{
          path: fullPath,
          name: part,
          depth: i,
          directNodes: [],
          children: new Map(),
          childList: []
        }});
      }}
      currNode = currMap.get(part);
      currMap = currNode.children;
    }}
    return currNode;
  }}

  for (const n of nodes) {{
    const fNode = getOrCreate(n.folder);
    fNode.directNodes.push(n);
  }}

  function finalize(fNode) {{
    fNode.directNodes.sort((a, b) => b.deg - a.deg || a.id.localeCompare(b.id));
    fNode.childList = Array.from(fNode.children.values()).sort((a, b) => a.name.localeCompare(b.name));
    for (const ch of fNode.childList) finalize(ch);
  }}

  const roots = Array.from(rootMap.values()).sort((a, b) => a.name.localeCompare(b.name));
  for (const r of roots) finalize(r);
  return roots;
}}

// Pack rectangular items into balanced rows (or single column in Columns mode)
function packItems(items, gapX, gapY, singleColumn) {{
  if (items.length === 0) return {{ w: 0, h: 0 }};
  if (singleColumn) {{
    let maxW = 0, totalH = 0;
    for (const it of items) {{
      if (it.w > maxW) maxW = it.w;
      totalH += it.h;
    }}
    totalH += Math.max(0, items.length - 1) * gapY;
    let y = 0;
    for (const it of items) {{
      it._px = maxW / 2;
      it._py = y + it.h / 2;
      y += it.h + gapY;
    }}
    return {{ w: maxW, h: totalH }};
  }}

  // Target aspect-balanced row width based on total area
  const totalArea = items.reduce((s, it) => s + (it.w + gapX) * (it.h + gapY), 0);
  const maxItemW = items.reduce((m, it) => Math.max(m, it.w), 0);
  const targetRowW = Math.max(maxItemW, Math.sqrt(totalArea * 1.45));

  const rows = [];
  let row = [], rowW = 0, rowH = 0;
  for (const it of items) {{
    const addW = row.length === 0 ? it.w : gapX + it.w;
    if (row.length > 0 && rowW + addW > targetRowW) {{
      rows.push({{ items: row, w: rowW, h: rowH }});
      row = [it];
      rowW = it.w;
      rowH = it.h;
    }} else {{
      row.push(it);
      rowW += addW;
      if (it.h > rowH) rowH = it.h;
    }}
  }}
  if (row.length > 0) rows.push({{ items: row, w: rowW, h: rowH }});

  let maxW = 0, totalH = 0;
  for (const r of rows) {{
    if (r.w > maxW) maxW = r.w;
    totalH += r.h;
  }}
  totalH += Math.max(0, rows.length - 1) * gapY;

  let y = 0;
  for (const r of rows) {{
    let x = (maxW - r.w) / 2;
    for (const it of r.items) {{
      it._px = x + it.w / 2;
      it._py = y + r.h / 2;
      x += it.w + gapX;
    }}
    y += r.h + gapY;
  }}
  return {{ w: maxW, h: totalH }};
}}

// Recursive nested folder-boundary layout (subfolders physically nested inside parent folders)
function layoutGroupedByFolder() {{
  folderTreeRoots = buildFolderTree(viewNodes);
  ctx.font = '700 11.5px "Inter", "Roboto", system-ui, sans-serif';
  const singleCol = currentLayout === 'columns';

  function measureTree(fNode) {{
    const padX = 18, padTop = 32, padBottom = 16;
    const nodeGapX = 12, nodeGapY = 10;
    const childGapX = 20, childGapY = 18;

    for (const ch of fNode.childList) measureTree(ch);

    // Pack direct files/headers first, then child subfolders below (or beside in Columns)
    const directItems = fNode.directNodes.map(n => ({{ ref: n, w: n.w, h: n.h, isNode: true }}));
    const childItems = fNode.childList.map(ch => ({{ ref: ch, w: ch.w, h: ch.h, isNode: false }}));

    const directBox = packItems(directItems, nodeGapX, nodeGapY, singleCol);
    const childBox = packItems(childItems, childGapX, childGapY, singleCol && fNode.depth >= 1);

    const isProj = subprojectSet.has(fNode.path);
    const headerW = Math.ceil(ctx.measureText((isProj ? '◆ ' : '') + fNode.name).width) + (isProj ? 90 : 28);
    const gapBetween = (directItems.length > 0 && childItems.length > 0) ? 18 : 0;

    let innerW, innerH;
    if (singleCol && fNode.depth === 0 && directItems.length > 0 && childItems.length > 0) {{
      // Top-level Columns: place direct files beside child subfolder columns
      innerW = directBox.w + 24 + childBox.w;
      innerH = Math.max(directBox.h, childBox.h);
      for (const it of directItems) {{
        it.ref._lx = -innerW / 2 + it._px;
        it.ref._ly = -innerH / 2 + it._py;
      }}
      for (const it of childItems) {{
        it.ref._lx = -innerW / 2 + directBox.w + 24 + it._px;
        it.ref._ly = -innerH / 2 + it._py;
      }}
    }} else {{
      innerW = Math.max(directBox.w, childBox.w);
      innerH = directBox.h + gapBetween + childBox.h;
      const topY = -innerH / 2;
      for (const it of directItems) {{
        it.ref._lx = -directBox.w / 2 + it._px;
        it.ref._ly = topY + it._py;
      }}
      for (const it of childItems) {{
        it.ref._lx = -childBox.w / 2 + it._px;
        it.ref._ly = topY + directBox.h + gapBetween + it._py;
      }}
    }}

    fNode.w = Math.max(headerW, innerW + padX * 2);
    fNode.h = innerH + padTop + padBottom;
    // Shift children down slightly to account for asymmetric padTop vs padBottom
    const yBias = (padTop - padBottom) / 2;
    for (const it of directItems) it.ref._ly += yBias;
    for (const it of childItems) it.ref._ly += yBias;
  }}

  for (const r of folderTreeRoots) measureTree(r);

  // Place top-level folder roots cleanly side-by-side (Columns) or area-balanced (Clustered)
  const rootItems = folderTreeRoots.map(r => ({{ ref: r, w: r.w, h: r.h }}));
  const rootBox = packItems(rootItems, 44, 44, false);

  function applyWorld(fNode, wx, wy) {{
    fNode.x = wx;
    fNode.y = wy;
    for (const n of fNode.directNodes) {{
      n.x = wx + n._lx;
      n.y = wy + n._ly;
    }}
    for (const ch of fNode.childList) {{
      applyWorld(ch, wx + ch._lx, wy + ch._ly);
    }}
  }}

  for (const it of rootItems) {{
    applyWorld(it.ref, -rootBox.w / 2 + it._px, -rootBox.h / 2 + it._py);
  }}
}}

function domainGroup(folder) {{
  if (!folder || folder === '(root)') return '(root)';
  const parts = folder.split('/');
  return parts.length >= 2 ? `${{parts[0]}}/${{parts[1]}}` : parts[0];
}}

// Fast ordered layout #1: Folder-Sector Radial with Barycenter ordering + gentle overlap relaxation
function layoutClusteredRadial() {{
  const W = window.innerWidth, H = window.innerHeight;
  const cx = W / 2, cy = H / 2;

  // Group nodes by domain (top 2 folder segments) so related topics sit in contiguous sectors
  const groups = new Map();
  for (const n of viewNodes) {{
    const g = domainGroup(n.folder);
    if (!groups.has(g)) groups.set(g, []);
    groups.get(g).push(n);
  }}
  const groupKeys = Array.from(groups.keys()).sort((a, b) => a.localeCompare(b));
  const totalNodes = Math.max(1, viewNodes.length);

  // Allocate angular span proportional to group size
  let angleCursor = -Math.PI / 2;
  const baseR = Math.max(220, Math.sqrt(totalNodes) * 68);

  for (const gKey of groupKeys) {{
    const gNodes = groups.get(gKey);
    // Order within group: highest degree (hubs) first, then alphabetical by folder/id
    gNodes.sort((a, b) => b.deg - a.deg || a.folder.localeCompare(b.folder) || a.id.localeCompare(b.id));
    const span = (gNodes.length / totalNodes) * Math.PI * 2;
    const padSpan = Math.max(0.06, span * 0.88);
    const startA = angleCursor + (span - padSpan) / 2;

    // Place hubs on inner rings, lower-degree nodes on outer rings within the sector
    const rings = Math.max(1, Math.ceil(Math.sqrt(gNodes.length / 2.2)));
    for (let i = 0; i < gNodes.length; i++) {{
      const ring = Math.min(rings - 1, Math.floor((i / gNodes.length) * rings));
      const ringStart = Math.floor((ring / rings) * gNodes.length);
      const ringEnd = Math.max(ringStart + 1, Math.floor(((ring + 1) / rings) * gNodes.length));
      const posInRing = i - ringStart;
      const countInRing = Math.max(1, ringEnd - ringStart);
      const frac = countInRing === 1 ? 0.5 : posInRing / (countInRing - 1);
      const ang = startA + frac * padSpan;
      const r = baseR * (0.48 + (ring + 0.5) / rings * 0.82);
      gNodes[i].x = cx + Math.cos(ang) * r;
      gNodes[i].y = cy + Math.sin(ang) * r;
    }}
    angleCursor += span;
  }}

  // Light local refinement (pull connected nodes slightly closer without breaking sector order)
  alpha = 0.45;
  for (let t = 0; t < 35; t++) stepPhysics();
  relaxOverlaps(42);
}}

// Fast ordered layout #2: Layered Columns by folder group with Sugiyama-style barycenter sorting
function layoutColumns() {{
  const adj = new Map(viewNodes.map(n => [n.id, []]));
  for (const e of viewEdges) {{
    adj.get(e.from).push(e.to);
    adj.get(e.to).push(e.from);
  }}

  // Group into columns by top-level/second-level folder
  const colMap = new Map();
  for (const n of viewNodes) {{
    const key = domainGroup(n.folder);
    if (!colMap.has(key)) colMap.set(key, []);
    colMap.get(key).push(n);
  }}
  const colKeys = Array.from(colMap.keys()).sort((a, b) => a.localeCompare(b));
  const cols = colKeys.map(k => {{
    const arr = colMap.get(k);
    arr.sort((a, b) => b.deg - a.deg || a.id.localeCompare(b.id));
    return arr;
  }});

  // Assign initial Y positions
  const gapY = 14;
  function assignPositions() {{
    let xCursor = 0;
    for (let c = 0; c < cols.length; c++) {{
      const col = cols[c];
      let maxW = 120;
      let totalH = 0;
      for (const n of col) {{
        if (n.w > maxW) maxW = n.w;
        totalH += n.h + gapY;
      }}
      let yCursor = -totalH / 2;
      const colCenterX = xCursor + maxW / 2;
      for (const n of col) {{
        n.x = colCenterX;
        n.y = yCursor + n.h / 2;
        yCursor += n.h + gapY;
      }}
      xCursor += maxW + 130;
    }}
  }}
  assignPositions();

  // 4 fast barycenter sweeps to minimize edge crossings between columns
  for (let sweep = 0; sweep < 4; sweep++) {{
    for (let c = 0; c < cols.length; c++) {{
      const col = cols[c];
      const bary = new Map();
      for (const n of col) {{
        const nbrs = adj.get(n.id) || [];
        if (nbrs.length === 0) {{
          bary.set(n.id, n.y);
        }} else {{
          let sum = 0;
          for (const id of nbrs) sum += byId.get(id).y;
          bary.set(n.id, sum / nbrs.length);
        }}
      }}
      col.sort((a, b) => bary.get(a.id) - bary.get(b.id));
    }}
    assignPositions();
  }}
}}

function relaxOverlaps(passes) {{
  const nLen = viewNodes.length;
  for (let p = 0; p < passes; p++) {{
    let moved = false;
    for (let i = 0; i < nLen; i++) {{
      const a = viewNodes[i];
      for (let j = i + 1; j < nLen; j++) {{
        const b = viewNodes[j];
        const dx = b.x - a.x, dy = b.y - a.y;
        const minW = (a.w + b.w) * 0.5 + 14;
        const minH = (a.h + b.h) * 0.5 + 12;
        const ox = minW - Math.abs(dx), oy = minH - Math.abs(dy);
        if (ox > 0 && oy > 0) {{
          moved = true;
          if (ox < oy) {{
            const s = dx >= 0 ? 1 : -1;
            a.x -= s * ox * 0.52; b.x += s * ox * 0.52;
          }} else {{
            const s = dy >= 0 ? 1 : -1;
            a.y -= s * oy * 0.52; b.y += s * oy * 0.52;
          }}
        }}
      }}
    }}
    if (!moved) break;
  }}
}}

function stepPhysics() {{
  if (alpha < 0.004) {{ alpha = 0; return; }}
  const nLen = viewNodes.length;
  const repulse = nLen > 200 ? 1900 : 4200;
  const idealDist = nLen > 200 ? 145 : 185;
  const cx = window.innerWidth / 2;
  const cy = window.innerHeight / 2;

  for (let i = 0; i < nLen; i++) {{
    const a = viewNodes[i];
    for (let j = i + 1; j < nLen; j++) {{
      const b = viewNodes[j];
      const dx = b.x - a.x, dy = b.y - a.y;
      const minW = (a.w + b.w) * 0.5 + 14;
      const minH = (a.h + b.h) * 0.5 + 12;
      const ox = minW - Math.abs(dx), oy = minH - Math.abs(dy);
      if (ox > 0 && oy > 0) {{
        const push = 0.35 * alpha + 0.08;
        if (ox < oy) {{
          const s = dx >= 0 ? 1 : -1;
          a.vx -= s * ox * push; b.vx += s * ox * push;
        }} else {{
          const s = dy >= 0 ? 1 : -1;
          a.vy -= s * oy * push; b.vy += s * oy * push;
        }}
      }}
      const d2 = dx * dx + dy * dy + 40;
      if (d2 > 380000) continue;
      const d = Math.sqrt(d2);
      const f = (repulse * alpha) / d2;
      a.vx -= (dx / d) * f; a.vy -= (dy / d) * f;
      b.vx += (dx / d) * f; b.vy += (dy / d) * f;
    }}
    a.vx += (cx - a.x) * 0.006 * alpha;
    a.vy += (cy - a.y) * 0.006 * alpha;
  }}

  for (const e of viewEdges) {{
    const a = byId.get(e.from), b = byId.get(e.to);
    const dx = b.x - a.x, dy = b.y - a.y;
    const d = Math.sqrt(dx * dx + dy * dy) || 1;
    const target = e.structural ? idealDist * 0.65 : idealDist;
    const pull = (d - target) * 0.04 * alpha;
    a.vx += (dx / d) * pull; a.vy += (dy / d) * pull;
    b.vx -= (dx / d) * pull; b.vy -= (dy / d) * pull;
  }}

  const maxStep = 16 * alpha + 0.5;
  for (const n of viewNodes) {{
    if (n === draggingNode) continue;
    n.vx *= 0.56; n.vy *= 0.56;
    const sp = Math.sqrt(n.vx * n.vx + n.vy * n.vy);
    if (sp > maxStep) {{ n.vx = (n.vx / sp) * maxStep; n.vy = (n.vy / sp) * maxStep; }}
    n.x += n.vx; n.y += n.vy;
  }}
  alpha *= 0.965;
}}

function stepSprings() {{
  let active = false;
  // Expressive camera spring (stiffness 0.16, damping 0.72 — snappy with subtle M3 cushion)
  if (camSpringActive) {{
    camVX = (camVX + (targetCamX - camX) * 0.16) * 0.72;
    camVY = (camVY + (targetCamY - camY) * 0.16) * 0.72;
    camVS = (camVS + (targetCamScale - camScale) * 0.16) * 0.72;
    camX += camVX; camY += camVY; camScale += camVS;
    if (
      Math.abs(targetCamX - camX) < 0.3 && Math.abs(targetCamY - camY) < 0.3 &&
      Math.abs(targetCamScale - camScale) < 0.001 &&
      Math.abs(camVX) < 0.2 && Math.abs(camVY) < 0.2
    ) {{
      camX = targetCamX; camY = targetCamY; camScale = targetCamScale;
      camVX = camVY = camVS = 0;
      camSpringActive = false;
    }} else {{
      active = true;
    }}
  }}
  // Node hover expressive spring scale (slight bouncy overshoot on hover)
  const focus = pinned || hovered;
  for (const n of viewNodes) {{
    const tgt = n === focus ? 1.08 : 1.0;
    const diff = tgt - n.scaleAnim;
    if (Math.abs(diff) > 0.002 || Math.abs(n.scaleVel) > 0.002) {{
      n.scaleVel = (n.scaleVel + diff * 0.24) * 0.68;
      n.scaleAnim += n.scaleVel;
      active = true;
    }} else {{
      n.scaleAnim = tgt;
      n.scaleVel = 0;
    }}
  }}
  return active;
}}

function scheduleAnim() {{
  if (rafId !== null) return;
  function frame() {{
    rafId = null;
    const phys = alpha > 0.004 || draggingNode;
    if (phys) stepPhysics();
    const spr = stepSprings();
    draw();
    if (phys || spr) rafId = requestAnimationFrame(frame);
  }}
  rafId = requestAnimationFrame(frame);
}}

function fitToScreen(animate = true) {{
  if (viewNodes.length === 0) {{
    targetCamX = 0; targetCamY = 0; targetCamScale = 1;
  }} else {{
    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
    for (const n of viewNodes) {{
      if (n.x - n.w / 2 < minX) minX = n.x - n.w / 2;
      if (n.x + n.w / 2 > maxX) maxX = n.x + n.w / 2;
      if (n.y - n.h / 2 < minY) minY = n.y - n.h / 2;
      if (n.y + n.h / 2 > maxY) maxY = n.y + n.h / 2;
    }}
    const pad = 96;
    const bw = Math.max(140, maxX - minX);
    const bh = Math.max(140, maxY - minY);
    const W = window.innerWidth, H = window.innerHeight;
    targetCamScale = Math.min(1.35, Math.min((W - pad * 2) / bw, (H - pad * 2) / bh));
    const midX = (minX + maxX) / 2, midY = (minY + maxY) / 2;
    targetCamX = W / 2 - midX * targetCamScale;
    targetCamY = H / 2 - midY * targetCamScale;
  }}
  if (animate) {{
    camSpringActive = true;
    scheduleAnim();
  }} else {{
    camX = targetCamX; camY = targetCamY; camScale = targetCamScale;
    camVX = camVY = camVS = 0; camSpringActive = false;
  }}
}}

function screenToWorld(sx, sy) {{
  return {{ x: (sx - camX) / camScale, y: (sy - camY) / camScale }};
}}

function findNodeAt(sx, sy) {{
  const p = screenToWorld(sx, sy);
  for (let i = viewNodes.length - 1; i >= 0; i--) {{
    const n = viewNodes[i];
    if (currentStyle === 'box') {{
      if (Math.abs(p.x - n.x) <= n.w / 2 && Math.abs(p.y - n.y) <= n.h / 2) return n;
    }} else {{
      const hitR = 15 / Math.max(0.5, camScale);
      const dx = n.x - p.x, dy = n.y - p.y;
      if (dx * dx + dy * dy <= hitR * hitR) return n;
    }}
  }}
  return null;
}}

function rectsOverlap(a, b) {{
  return a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y;
}}

function drawBackgroundGrid(W, H) {{
  const step = 36 * camScale;
  if (step < 14) return;
  const offX = ((camX % step) + step) % step;
  const offY = ((camY % step) + step) % step;
  ctx.fillStyle = 'rgba(228, 230, 240, 0.055)';
  for (let x = offX; x < W; x += step) {{
    for (let y = offY; y < H; y += step) {{
      ctx.fillRect(x, y, 1.5, 1.5);
    }}
  }}
}}

function draw() {{
  const W = window.innerWidth, H = window.innerHeight;
  ctx.clearRect(0, 0, W, H);
  drawBackgroundGrid(W, H);

  ctx.save();
  ctx.translate(camX, camY);
  ctx.scale(camScale, camScale);

  const focusNode = pinned || hovered;
  const focusNeighbors = new Set();
  if (focusNode) {{
    focusNeighbors.add(focusNode.id);
    for (const e of viewEdges) {{
      if (e.from === focusNode.id) focusNeighbors.add(e.to);
      if (e.to === focusNode.id) focusNeighbors.add(e.from);
    }}
  }}

  // 0. Draw nested folder & subfolder boundary containers (outer-to-inner)
  if (groupByFolder && folderTreeRoots.length > 0) {{
    ctx.font = '700 11.5px "Inter", "Roboto", system-ui, sans-serif';
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';

    // Compute live nested bounding boxes bottom-up so dragging nodes smoothly stretches parent folders
    function computeBounds(fNode) {{
      let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
      let anyInSelected = false, anyFocused = false;

      for (const n of fNode.directNodes) {{
        const hw = currentStyle === 'box' ? n.w / 2 : 16;
        const hh = currentStyle === 'box' ? n.h / 2 : 16;
        if (n.x - hw < minX) minX = n.x - hw;
        if (n.x + hw > maxX) maxX = n.x + hw;
        if (n.y - hh < minY) minY = n.y - hh;
        if (n.y + hh > maxY) maxY = n.y + hh;
        if (n.inSelectedFolder) anyInSelected = true;
        if (focusNode && focusNeighbors.has(n.id)) anyFocused = true;
      }}

      for (const ch of fNode.childList) {{
        const cb = computeBounds(ch);
        if (!cb) continue;
        if (cb.x < minX) minX = cb.x;
        if (cb.x + cb.w > maxX) maxX = cb.x + cb.w;
        if (cb.y < minY) minY = cb.y;
        if (cb.y + cb.h > maxY) maxY = cb.y + cb.h;
        if (cb.anyInSelected) anyInSelected = true;
        if (cb.anyFocused) anyFocused = true;
      }}

      if (!isFinite(minX)) {{ fNode._bounds = null; return null; }}

      const padX = 16, padTop = 30, padBottom = 14;
      const isProj = subprojectSet.has(fNode.path);
      const labelW = ctx.measureText((isProj ? '◆ ' : '') + fNode.name).width + (isProj ? 88 : 26);
      const bw = Math.max(labelW, (maxX - minX) + padX * 2);
      const bh = (maxY - minY) + padTop + padBottom;
      const bx = (minX + maxX) / 2 - bw / 2;
      const by = minY - padTop;

      fNode._bounds = {{ x: bx, y: by, w: bw, h: bh, anyInSelected, anyFocused }};
      return fNode._bounds;
    }}

    const depthFills = [
      'rgba(24, 27, 35, 0.78)',
      'rgba(33, 37, 48, 0.76)',
      'rgba(42, 47, 61, 0.74)',
      'rgba(51, 57, 74, 0.74)'
    ];
    const depthRadii = [24, 18, 14, 11];

    function drawFolderBox(fNode) {{
      const b = fNode._bounds;
      if (!b) return;
      const d = Math.min(3, fNode.depth);
      const isProj = subprojectSet.has(fNode.path);

      ctx.save();
      roundRectPath(ctx, b.x, b.y, b.w, b.h, depthRadii[d]);
      if (isProj) {{
        if (b.anyInSelected) {{
          ctx.shadowColor = b.anyFocused ? 'rgba(245, 194, 107, 0.34)' : 'rgba(245, 194, 107, 0.18)';
          ctx.shadowBlur = b.anyFocused ? 20 : 12;
        }}
        ctx.fillStyle = b.anyFocused
          ? 'rgba(245, 194, 107, 0.14)'
          : b.anyInSelected
            ? 'rgba(245, 194, 107, 0.075)'
            : 'rgba(28, 26, 22, 0.45)';
      }} else {{
        ctx.fillStyle = b.anyFocused
          ? `rgba(43, 68, 120, ${{0.16 + d * 0.05}})`
          : b.anyInSelected
            ? depthFills[d]
            : 'rgba(20, 23, 30, 0.45)';
      }}
      ctx.fill();
      ctx.restore();

      ctx.save();
      roundRectPath(ctx, b.x, b.y, b.w, b.h, depthRadii[d]);
      if (!b.anyInSelected) ctx.setLineDash([6, 4]);
      if (isProj) {{
        ctx.strokeStyle = b.anyFocused
          ? 'rgba(255, 224, 150, 0.92)'
          : b.anyInSelected
            ? 'rgba(245, 194, 107, 0.68)'
            : 'rgba(180, 145, 85, 0.32)';
        ctx.lineWidth = (b.anyFocused ? 2.6 : 2.1) / Math.max(0.5, camScale);
      }} else {{
        ctx.strokeStyle = b.anyFocused
          ? 'rgba(173, 198, 255, 0.55)'
          : b.anyInSelected
            ? `rgba(138, 174, 248, ${{0.20 + d * 0.06}})`
            : 'rgba(68, 73, 90, 0.30)';
        ctx.lineWidth = (fNode.depth === 0 ? 1.6 : 1.2) / Math.max(0.5, camScale);
      }}
      ctx.stroke();
      ctx.restore();

      if (camScale >= 0.18) {{
        if (isProj) {{
          const titleStr = '◆ ' + fNode.name;
          ctx.fillStyle = b.anyFocused ? '#fff2d1' : b.anyInSelected ? '#ffd584' : '#9c865b';
          ctx.fillText(titleStr, b.x + 14, b.y + 15);
          const tw = ctx.measureText(titleStr).width;
          // Draw compact PROJECT pill badge next to highlighted project folder title
          const badgeX = b.x + 14 + tw + 8;
          const badgeY = b.y + 7;
          const badgeW = 54;
          const badgeH = 16;
          roundRectPath(ctx, badgeX, badgeY, badgeW, badgeH, 8);
          ctx.fillStyle = b.anyInSelected ? 'rgba(245, 194, 107, 0.22)' : 'rgba(180, 145, 85, 0.12)';
          ctx.fill();
          ctx.strokeStyle = b.anyInSelected ? 'rgba(245, 194, 107, 0.55)' : 'rgba(180, 145, 85, 0.25)';
          ctx.lineWidth = 1 / Math.max(0.5, camScale);
          ctx.stroke();
          ctx.save();
          ctx.font = '700 9px "Inter", "Roboto", system-ui, sans-serif';
          ctx.textAlign = 'center';
          ctx.fillStyle = b.anyInSelected ? '#ffe09e' : '#8f7b55';
          ctx.fillText('PROJECT', badgeX + badgeW / 2, b.y + 15.5);
          ctx.restore();
        }} else {{
          ctx.fillStyle = b.anyFocused ? '#d8e2ff' : b.anyInSelected ? '#a9c2fa' : '#6c7287';
          ctx.fillText(fNode.name, b.x + 14, b.y + 15);
        }}
      }}

      for (const ch of fNode.childList) drawFolderBox(ch);
    }}

    for (const r of folderTreeRoots) {{
      computeBounds(r);
      drawFolderBox(r);
    }}
  }}

  // 1. Organic curved Bézier edges (bundled toward center in Clustered mode to reduce visual tangle)
  const bundleCx = viewNodes.length ? viewNodes.reduce((s, n) => s + n.x, 0) / viewNodes.length : 0;
  const bundleCy = viewNodes.length ? viewNodes.reduce((s, n) => s + n.y, 0) / viewNodes.length : 0;

  for (const e of viewEdges) {{
    const a = byId.get(e.from), b = byId.get(e.to);
    const isFocusEdge = focusNode && (e.from === focusNode.id || e.to === focusNode.id);
    const active = !focusNode || isFocusEdge;
    const mx = (a.x + b.x) / 2, my = (a.y + b.y) / 2;
    const dx = b.x - a.x, dy = b.y - a.y;

    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    if (currentLayout === 'columns') {{
      const cpx = Math.max(45, Math.abs(dx) * 0.45);
      ctx.bezierCurveTo(a.x + (dx >= 0 ? cpx : -cpx), a.y, b.x - (dx >= 0 ? cpx : -cpx), b.y, b.x, b.y);
    }} else {{
      // Pull control point gently toward centroid for clean hierarchical edge bundling
      const sameGroup = domainGroup(a.folder) === domainGroup(b.folder);
      const bundle = sameGroup ? 0.12 : 0.32;
      const cx = mx * (1 - bundle) + bundleCx * bundle - dy * 0.04;
      const cy = my * (1 - bundle) + bundleCy * bundle + dx * 0.04;
      ctx.quadraticCurveTo(cx, cy, b.x, b.y);
    }}
    ctx.strokeStyle = isFocusEdge
      ? 'rgba(173, 198, 255, 0.88)'
      : active
        ? (e.structural ? 'rgba(166, 171, 190, 0.24)' : 'rgba(138, 174, 248, 0.28)')
        : 'rgba(68, 73, 90, 0.10)';
    ctx.lineWidth = (isFocusEdge ? 2.4 : Math.min(3.2, 1.0 + Math.log2(e.count || 1) * 0.55)) / Math.max(0.6, camScale);
    ctx.stroke();
  }}

  // 2. Nodes (M3 Expressive Rounded Pills or Dots)
  const placedLabels = [];
  const drawOrder = [...viewNodes].sort((a, b) => {{
    const pa = (a === focusNode ? 1e6 : 0) + (query && a.id.toLowerCase().includes(query) ? 1e4 : 0) + a.deg;
    const pb = (b === focusNode ? 1e6 : 0) + (query && b.id.toLowerCase().includes(query) ? 1e4 : 0) + b.deg;
    return pb - pa;
  }});

  if (currentStyle === 'box') {{
    ctx.font = '600 12px "Inter", "Roboto", system-ui, sans-serif';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';

    // Draw background nodes first, focused node on top
    for (let i = drawOrder.length - 1; i >= 0; i--) {{
      const n = drawOrder[i];
      const matchQuery = !query || n.id.toLowerCase().includes(query) || n.title.toLowerCase().includes(query);
      const active = matchQuery && (!focusNode || focusNeighbors.has(n.id));
      const sc = n.scaleAnim || 1.0;
      const w = n.w * sc, h = n.h * sc;
      const x = n.x - w / 2, y = n.y - h / 2;
      const radius = n.kind === 'folder' ? 14 : n.kind === 'file' ? 11 : 9;

      ctx.save();
      if (n === focusNode) {{
        ctx.shadowColor = 'rgba(173, 198, 255, 0.45)';
        ctx.shadowBlur = 18;
      }} else if (active) {{
        ctx.shadowColor = 'rgba(0, 0, 0, 0.35)';
        ctx.shadowBlur = 8;
        ctx.shadowOffsetY = 2;
      }}

      roundRectPath(ctx, x, y, w, h, radius);

      let fill, stroke, textColor;
      if (!active) {{
        fill = '#161920'; stroke = '#232733'; textColor = '#3f4556';
      }} else if (!n.inSelectedFolder) {{
        fill = '#1b1e26'; stroke = '#53596d'; textColor = '#a6abbe';
      }} else if (n.kind === 'folder') {{
        fill = '#2b4478'; stroke = '#82a5ff'; textColor = '#d8e2ff';
      }} else if (n.kind === 'file') {{
        fill = '#2a3144'; stroke = '#7c8bb0'; textColor = '#e4e6f0';
      }} else {{
        fill = '#483157'; stroke = '#c997e6'; textColor = '#f5d9ff';
      }}

      if (n === focusNode) {{
        stroke = '#ffffff';
      }}

      ctx.fillStyle = fill;
      ctx.fill();
      ctx.restore();

      ctx.save();
      roundRectPath(ctx, x, y, w, h, radius);
      if (!n.inSelectedFolder && active) ctx.setLineDash([4, 3]);
      ctx.strokeStyle = stroke;
      ctx.lineWidth = (n === focusNode ? 2.2 : 1.25) / Math.max(0.6, camScale);
      ctx.stroke();
      ctx.restore();

      if (camScale >= 0.34 || n === focusNode || (query && matchQuery)) {{
        ctx.fillStyle = textColor;
        ctx.fillText(n.label, n.x, n.y + 0.5);
      }}
    }}
  }} else {{
    const dotRadius = (n) => 4.5 + Math.min(18, Math.sqrt(n.deg) * 3.4);

    for (const n of viewNodes) {{
      const matchQuery = !query || n.id.toLowerCase().includes(query) || n.title.toLowerCase().includes(query);
      const active = matchQuery && (!focusNode || focusNeighbors.has(n.id));
      const r = dotRadius(n) * (n.scaleAnim || 1.0);
      ctx.beginPath();
      ctx.arc(n.x, n.y, r, 0, Math.PI * 2);
      ctx.fillStyle = !active ? '#272b36' : !n.inSelectedFolder ? '#646a7d' : n.kind === 'folder' ? '#adc6ff' : n.kind === 'file' ? '#dbe2f9' : '#e0b3ff';
      ctx.fill();
      if (n === focusNode) {{
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = 2.2 / camScale;
        ctx.stroke();
      }}
    }}

    const fontPx = Math.max(10, Math.min(13, 11.5 / Math.sqrt(camScale)));
    ctx.font = `600 ${{fontPx}}px "Inter", "Roboto", system-ui, sans-serif`;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'middle';

    for (const n of drawOrder) {{
      const matchQuery = !query || n.id.toLowerCase().includes(query) || n.title.toLowerCase().includes(query);
      const active = matchQuery && (!focusNode || focusNeighbors.has(n.id));
      if (!active && n !== focusNode) continue;
      const baseR = dotRadius(n);
      const sx = (n.x + baseR + 5) * camScale + camX;
      const sy = n.y * camScale + camY;
      const sw = ctx.measureText(n.label).width * camScale + 8;
      const sh = fontPx * camScale + 6;
      const box = {{ x: sx, y: sy - sh / 2, w: sw, h: sh }};
      if (n !== focusNode && placedLabels.some(prev => rectsOverlap(prev, box))) continue;
      placedLabels.push(box);
      ctx.fillStyle = !n.inSelectedFolder ? '#a6abbe' : '#e4e6f0';
      ctx.fillText(n.label, n.x + baseR + 5, n.y);
    }}
  }}

  ctx.restore();
}}

// Pointer interactions (5px drag guard so simple clicks never move nodes or re-heat physics)
canvas.addEventListener('mousedown', e => {{
  camSpringActive = false;
  downX = e.clientX;
  downY = e.clientY;
  dragMoved = false;
  const hit = findNodeAt(e.clientX, e.clientY);
  if (hit) {{
    candidateDragNode = hit;
  }} else {{
    panning = true;
    panStartX = e.clientX - camX;
    panStartY = e.clientY - camY;
  }}
}});

canvas.addEventListener('mousemove', e => {{
  if (candidateDragNode && !draggingNode) {{
    const dist = Math.hypot(e.clientX - downX, e.clientY - downY);
    if (dist > 5) {{
      draggingNode = candidateDragNode;
      dragMoved = true;
    }}
  }}
  if (draggingNode) {{
    dragMoved = true;
    const p = screenToWorld(e.clientX, e.clientY);
    draggingNode.x = p.x;
    draggingNode.y = p.y;
    draggingNode.vx = 0;
    draggingNode.vy = 0;
    draw();
    return;
  }}
  if (panning) {{
    if (Math.hypot(e.clientX - downX, e.clientY - downY) > 3) {{
      dragMoved = true;
    }}
    camX = e.clientX - panStartX;
    camY = e.clientY - panStartY;
    draw();
    return;
  }}
  const prev = hovered;
  hovered = findNodeAt(e.clientX, e.clientY);
  if (hovered !== prev) {{
    canvas.style.cursor = hovered ? 'pointer' : 'grab';
    updateInspector();
    scheduleAnim();
  }}
}});

window.addEventListener('mouseup', () => {{
  if (candidateDragNode && !dragMoved) {{
    pinned = pinned === candidateDragNode ? null : candidateDragNode;
    updateInspector();
    scheduleAnim();
  }} else if (panning && !dragMoved) {{
    if (pinned) {{
      pinned = null;
      updateInspector();
      scheduleAnim();
    }}
  }}
  candidateDragNode = null;
  draggingNode = null;
  panning = false;
}});

canvas.addEventListener('wheel', e => {{
  e.preventDefault();
  camSpringActive = false;
  const zoom = e.deltaY < 0 ? 1.12 : 0.89;
  const mx = e.clientX, my = e.clientY;
  const wx = (mx - camX) / camScale, wy = (my - camY) / camScale;
  camScale = Math.max(0.15, Math.min(6, camScale * zoom));
  camX = mx - wx * camScale;
  camY = my - wy * camScale;
  draw();
}}, {{ passive: false }});

// Segmented buttons
levelSeg.addEventListener('click', e => {{
  const btn = e.target.closest('button[data-val]');
  if (!btn) return;
  currentLevel = btn.dataset.val;
  for (const b of levelSeg.querySelectorAll('button')) b.classList.toggle('active', b === btn);
  rebuildView(true);
}});

styleSeg.addEventListener('click', e => {{
  const btn = e.target.closest('button[data-val]');
  if (!btn) return;
  currentStyle = btn.dataset.val;
  for (const b of styleSeg.querySelectorAll('button')) b.classList.toggle('active', b === btn);
  draw();
}});

layoutSeg.addEventListener('click', e => {{
  const btn = e.target.closest('button[data-val]');
  if (!btn) return;
  currentLayout = btn.dataset.val;
  for (const b of layoutSeg.querySelectorAll('button')) b.classList.toggle('active', b === btn);
  rebuildView(true);
}});

groupFoldersBtn.addEventListener('click', () => {{
  groupByFolder = !groupByFolder;
  groupFoldersBtn.classList.toggle('active', groupByFolder);
  groupFoldersBtn.textContent = groupByFolder ? '✓ Group by folder' : 'Group by folder';
  rebuildView(true);
}});

headerDepthSelect.addEventListener('change', () => rebuildView(true));

folderTrigger.addEventListener('click', e => {{
  e.stopPropagation();
  if (folderDropdown.classList.contains('open')) {{
    closeFolderDropdown();
  }} else {{
    openFolderDropdown();
  }}
}});
folderSearchInput.addEventListener('input', e => renderFolderOptions(e.target.value));
folderSearchInput.addEventListener('keydown', e => {{
  if (e.key === 'Escape') {{
    closeFolderDropdown();
  }} else if (e.key === 'Enter') {{
    const first = folderOptions.querySelector('.folder-opt');
    if (first) {{
      setSelectedFolder(first.dataset.val || '', true);
      closeFolderDropdown();
    }}
  }}
}});
document.addEventListener('click', e => {{
  if (!folderDropdown.contains(e.target) && !folderTrigger.contains(e.target)) {{
    closeFolderDropdown();
  }}
}});
window.addEventListener('resize', () => {{
  if (folderDropdown.classList.contains('open')) positionFolderDropdown();
}});

searchInput.addEventListener('input', e => {{ query = e.target.value.trim().toLowerCase(); draw(); }});
resetBtn.addEventListener('click', () => fitToScreen(true));

focusFolderBtn.addEventListener('click', () => {{
  if (!pinned) return;
  setSelectedFolder(selectedFolder === pinned.folder ? '' : pinned.folder, true);
}});
clearPinBtn.addEventListener('click', () => {{
  pinned = null;
  updateInspector();
  scheduleAnim();
}});

resize();
rebuildView(false);
</script>
</body>
</html>
"#
    )
}
