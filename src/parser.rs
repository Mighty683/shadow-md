use anyhow::{Context, Result};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExplicitLinkKind {
    Markdown,
    Wikilink,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExplicitLink {
    pub raw_target: String,
    pub kind: ExplicitLinkKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSection {
    /// Slugged breadcrumb path, e.g. "token-flow/refresh-rotation". Empty string "" for file preamble.
    pub anchor: String,
    /// Raw heading text (or file title for preamble)
    pub title: String,
    /// Heading depth (0 for file preamble, 1..=6 for H1..H6)
    pub level: u8,
    /// Parent anchor (None for top-level headings / preamble)
    pub parent_anchor: Option<String>,
    /// Full plain text body of this section (including heading title)
    pub text: String,
    /// 12-char BLAKE3 hash of this section's text
    pub hash: String,
    /// Explicit links found in this section
    pub explicit_links: Vec<ExplicitLink>,
    /// Tags found in this section (without leading '#')
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedFile {
    /// Vault-relative path with forward slashes, e.g. "projects/auth/oauth.md"
    pub rel_path: String,
    /// Title (first H1 or filename stem)
    pub title: String,
    /// 12-char BLAKE3 hash of the entire file content
    pub hash: String,
    /// File modification timestamp (unix seconds) and byte length for fast stat skip
    pub mtime_secs: u64,
    pub size_bytes: u64,
    /// Parsed sections in document order (index 0 may be preamble "" if non-empty, followed by headings)
    pub sections: Vec<ParsedSection>,
}

impl ParsedFile {
    pub fn node_id(rel_path: &str, anchor: &str) -> String {
        if anchor.is_empty() {
            rel_path.to_string()
        } else {
            format!("{rel_path}#{anchor}")
        }
    }
}

pub fn content_hash(input: &str) -> String {
    let hex = blake3::hash(input.as_bytes()).to_hex();
    hex.as_str()[..12].to_string()
}

pub fn slugify(heading: &str) -> String {
    let mut out = String::with_capacity(heading.len());
    let mut prev_dash = false;
    for ch in heading.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "section".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn normalize_rel_path(vault_root: &Path, full_path: &Path) -> Result<String> {
    let rel = full_path
        .strip_prefix(vault_root)
        .with_context(|| format!("{} is not inside {}", full_path.display(), vault_root.display()))?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        parts.push(comp.as_os_str().to_string_lossy().to_string());
    }
    Ok(parts.join("/"))
}

fn wikilink_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\]|]+)(?:\|[^\]]+)?\]\]").unwrap())
}

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|\s)#([A-Za-z][A-Za-z0-9_/-]*)").unwrap())
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn is_external_url(url: &str) -> bool {
    let lower = url.trim().to_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
}

pub fn parse_markdown_file(vault_root: &Path, full_path: &Path) -> Result<ParsedFile> {
    let rel_path = normalize_rel_path(vault_root, full_path)?;
    let meta = fs::metadata(full_path)
        .with_context(|| format!("failed to stat {}", full_path.display()))?;
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let size_bytes = meta.len();

    let content = fs::read_to_string(full_path)
        .with_context(|| format!("failed to read {}", full_path.display()))?;

    Ok(parse_markdown_str(&rel_path, &content, mtime_secs, size_bytes))
}

pub fn parse_markdown_str(
    rel_path: &str,
    content: &str,
    mtime_secs: u64,
    size_bytes: u64,
) -> ParsedFile {
    let file_hash = content_hash(content);
    let fallback_title = Path::new(rel_path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_path.to_string());

    // Strip YAML frontmatter if present at byte 0
    let body = strip_frontmatter(content);

    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(body, options);

    struct ActiveSection {
        anchor: String,
        title: String,
        level: u8,
        parent_anchor: Option<String>,
        text: String,
        non_code_text: String,
        explicit_links: Vec<ExplicitLink>,
    }

    let mut sections: Vec<ActiveSection> = vec![ActiveSection {
        anchor: String::new(),
        title: fallback_title.clone(),
        level: 0,
        parent_anchor: None,
        text: String::new(),
        non_code_text: String::new(),
        explicit_links: Vec::new(),
    }];

    // Stack of (level, full_anchor)
    let mut heading_stack: Vec<(u8, String)> = Vec::new();
    // Used anchors to deduplicate identical sibling heading paths
    let mut seen_anchors: HashMap<String, usize> = HashMap::new();

    let mut in_heading = false;
    let mut current_heading_level: u8 = 1;
    let mut current_heading_text = String::new();
    let mut in_code_block = false;
    let mut first_h1: Option<String> = None;

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = true;
                current_heading_level = heading_level_num(level);
                current_heading_text.clear();
            }
            Event::End(TagEnd::Heading(_)) => {
                in_heading = false;
                let title = current_heading_text.trim().to_string();
                if current_heading_level == 1 && first_h1.is_none() && !title.is_empty() {
                    first_h1 = Some(title.clone());
                }

                // Pop headings of equal or deeper level
                while let Some(&(lvl, _)) = heading_stack.last() {
                    if lvl >= current_heading_level {
                        heading_stack.pop();
                    } else {
                        break;
                    }
                }

                let parent_anchor = heading_stack.last().map(|(_, a)| a.clone());
                let slug = slugify(&title);
                let base_anchor = match &parent_anchor {
                    Some(parent) => format!("{parent}/{slug}"),
                    None => slug,
                };

                let count = seen_anchors.entry(base_anchor.clone()).or_insert(0);
                *count += 1;
                let unique_anchor = if *count == 1 {
                    base_anchor
                } else {
                    format!("{base_anchor}-{}", *count)
                };

                heading_stack.push((current_heading_level, unique_anchor.clone()));

                sections.push(ActiveSection {
                    anchor: unique_anchor,
                    title: title.clone(),
                    level: current_heading_level,
                    parent_anchor,
                    text: format!("{title}\n"),
                    non_code_text: String::new(),
                    explicit_links: Vec::new(),
                });
            }
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                if let Some(sec) = sections.last_mut() {
                    sec.text.push('\n');
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let target = dest_url.to_string();
                if !target.is_empty() && !is_external_url(&target) {
                    if let Some(sec) = sections.last_mut() {
                        sec.explicit_links.push(ExplicitLink {
                            raw_target: target,
                            kind: ExplicitLinkKind::Markdown,
                        });
                    }
                }
            }
            Event::Text(text) => {
                if in_heading {
                    current_heading_text.push_str(&text);
                } else if let Some(sec) = sections.last_mut() {
                    sec.text.push_str(&text);
                    if !in_code_block {
                        sec.non_code_text.push_str(&text);
                    }
                }
            }
            Event::Code(code) => {
                if in_heading {
                    current_heading_text.push_str(&code);
                } else if let Some(sec) = sections.last_mut() {
                    sec.text.push_str(&code);
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph) | Event::End(TagEnd::Item) => {
                if in_heading {
                    current_heading_text.push(' ');
                } else if let Some(sec) = sections.last_mut() {
                    sec.text.push('\n');
                    if !in_code_block {
                        sec.non_code_text.push('\n');
                    }
                }
            }
            _ => {}
        }
    }

    let file_title = first_h1.unwrap_or(fallback_title);

    // Extract wikilinks & tags over assembled non-code section text
    for sec in &mut sections {
        for cap in wikilink_regex().captures_iter(&sec.non_code_text) {
            if let Some(m) = cap.get(1) {
                sec.explicit_links.push(ExplicitLink {
                    raw_target: m.as_str().trim().to_string(),
                    kind: ExplicitLinkKind::Wikilink,
                });
            }
        }
    }

    // Keep preamble only if it has meaningful text/links/tags, OR if the file has no headings at all
    let has_headings = sections.len() > 1;
    let parsed_sections: Vec<ParsedSection> = sections
        .into_iter()
        .enumerate()
        .filter(|(idx, sec)| {
            if *idx == 0 && has_headings {
                !sec.text.trim().is_empty() || !sec.explicit_links.is_empty()
            } else {
                true
            }
        })
        .map(|(idx, mut sec)| {
            if idx == 0 && sec.anchor.is_empty() {
                sec.title = file_title.clone();
            }
            let mut tag_set: HashSet<String> = HashSet::new();
            for cap in tag_regex().captures_iter(&sec.non_code_text) {
                if let Some(m) = cap.get(1) {
                    tag_set.insert(m.as_str().to_lowercase());
                }
            }
            let mut tags: Vec<String> = tag_set.into_iter().collect();
            tags.sort();
            let trimmed = sec.text.trim().to_string();
            let hash = content_hash(&trimmed);
            ParsedSection {
                anchor: sec.anchor,
                title: sec.title,
                level: sec.level,
                parent_anchor: sec.parent_anchor,
                text: trimmed,
                hash,
                explicit_links: sec.explicit_links,
                tags,
            }
        })
        .collect();

    ParsedFile {
        rel_path: rel_path.to_string(),
        title: file_title,
        hash: file_hash,
        mtime_secs,
        size_bytes,
        sections: parsed_sections,
    }
}

fn strip_frontmatter(content: &str) -> &str {
    if let Some(rest) = content.strip_prefix("---\n").or_else(|| content.strip_prefix("---\r\n")) {
        if let Some(end_idx) = rest.find("\n---") {
            let after = &rest[end_idx + 4..];
            return after.strip_prefix('\r').unwrap_or(after).strip_prefix('\n').unwrap_or(after);
        }
    }
    content
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_headings_links_and_tags() {
        let md = r#"---
title: OAuth Notes
---
# Auth Flow

Uses [[Security Policy#JWT]] and [tokens](./tokens.md#rotation). #security #auth

## Token Flow

### Refresh Rotation

Rotate refresh tokens on every use.

### Refresh Rotation

Duplicate sibling heading gets deduplicated.
"#;
        let parsed = parse_markdown_str("projects/auth/oauth.md", md, 0, md.len() as u64);
        assert_eq!(parsed.title, "Auth Flow");
        assert_eq!(parsed.sections.len(), 4);
        assert_eq!(parsed.sections[0].anchor, "auth-flow");
        assert_eq!(parsed.sections[0].explicit_links.len(), 2);
        assert_eq!(parsed.sections[0].tags, vec!["auth", "security"]);
        assert_eq!(parsed.sections[1].anchor, "auth-flow/token-flow");
        assert_eq!(
            parsed.sections[2].anchor,
            "auth-flow/token-flow/refresh-rotation"
        );
        assert_eq!(
            parsed.sections[3].anchor,
            "auth-flow/token-flow/refresh-rotation-2"
        );
    }
}
