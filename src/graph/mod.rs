use crate::config::Config;
use crate::linker::{CorpusIndex, load_or_build_cache, tokenize_stemmed};
use crate::parser::{ExplicitLinkKind, ParsedFile, extract_line_slice, slugify};
use crate::storage::{
    FileShadow, discover_subprojects, load_all_folder_shadows, load_cross_shadow,
    path_is_in_subproject, split_folder_and_name,
};
use anyhow::{Result, bail};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    File,
    Section,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Structural,
    Explicit,
    Shadow,
}

impl EdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::Explicit => "explicit",
            EdgeKind::Shadow => "shadow",
            EdgeKind::Structural => "structural",
        }
    }
}

impl std::fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphNode {
    pub id: String,
    pub rel_path: String,
    pub anchor: String,
    pub folder: String,
    pub title: String,
    pub kind: NodeKind,
    pub level: u8,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedLink {
    pub from: String,
    pub raw_target: String,
    pub kind: ExplicitLinkKind,
    pub suggestion: Option<String>,
}

pub struct KnowledgeGraph {
    pub nodes: BTreeMap<String, GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub outgoing: HashMap<String, Vec<usize>>,
    pub incoming: HashMap<String, Vec<usize>>,
    pub files: BTreeMap<String, ParsedFile>,
    pub subprojects: Vec<String>,
    pub unresolved_links: Vec<UnresolvedLink>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocateHit {
    pub node_id: String,
    pub rel_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub title: String,
    pub score: f64,
    pub provenance: String,
    pub matched_terms: Vec<String>,
    pub connected_via: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelatedRef {
    pub node_id: String,
    pub direction: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextItem {
    pub node_id: String,
    pub rel_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub title: String,
    pub score: f64,
    pub provenance: String,
    pub content: String,
    pub truncated: bool,
    pub related: Vec<RelatedRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextBundle {
    pub query: String,
    pub budget_chars: usize,
    pub used_chars: usize,
    pub items: Vec<ContextItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnlinkedBridge {
    pub from: String,
    pub to: String,
    pub score: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub total_files: usize,
    pub total_nodes: usize,
    pub total_edges: usize,
    pub broken_links: Vec<UnresolvedLink>,
    pub stale_shadow_links: Vec<GraphEdge>,
    pub orphan_files: Vec<String>,
    pub unlinked_bridges: Vec<UnlinkedBridge>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathStep {
    pub from: String,
    pub to: String,
    pub direction: String,
    pub kind: EdgeKind,
    pub weight: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathResult {
    pub from: String,
    pub to: String,
    pub found: bool,
    pub hops: usize,
    pub total_cost: f64,
    pub steps: Vec<PathStep>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NeighborView {
    pub target: String,
    pub outgoing: Vec<GraphEdge>,
    pub incoming: Vec<GraphEdge>,
}
mod build;
mod inspect;
mod pagerank;
mod query;
