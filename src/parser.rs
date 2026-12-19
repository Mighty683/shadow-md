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
    /// 1-based inclusive start line in the source `.md` file
    #[serde(default)]
    pub start_line: usize,
    /// 1-based inclusive end line in the source `.md` file
    #[serde(default)]
    pub end_line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedFile {
    /// Vault-relative path with forward slashes, e.g. "projects/auth/oauth.md"
    pub rel_path: String,
    /// Title (first H1, frontmatter title, or filename stem)
    pub title: String,
    /// Aliases parsed from YAML frontmatter (plus frontmatter title if distinct from H1)
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Tags parsed from YAML frontmatter (lowercase, without leading '#')
    #[serde(default)]
    pub frontmatter_tags: Vec<String>,
    /// 12-char BLAKE3 hash of the entire file content
    pub hash: String,
    /// File modification timestamp (unix seconds + subsec nanos) and byte length for fast stat skip
    pub mtime_secs: u64,
    #[serde(default)]
    pub mtime_nanos: u32,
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
        } else if (ch.is_whitespace() || ch == '-' || ch == '_' || ch == '/')
            && !prev_dash
            && !out.is_empty()
        {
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
    let rel = full_path.strip_prefix(vault_root).with_context(|| {
        format!(
            "{} is not inside {}",
            full_path.display(),
            vault_root.display()
        )
    })?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().to_string());
            }
            _ => {}
        }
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
    let (mtime_secs, mtime_nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    let size_bytes = meta.len();

    let content = fs::read_to_string(full_path)
        .with_context(|| format!("failed to read {}", full_path.display()))?;

    let mut parsed = parse_markdown_str(&rel_path, &content, mtime_secs, size_bytes);
    parsed.mtime_nanos = mtime_nanos;
    Ok(parsed)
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

    // Parse YAML frontmatter if present at byte 0 (read-only metadata extraction)
    let (fm, body, body_offset) = parse_frontmatter(content);

    // Precompute 1-based line start byte offsets for exact section line spans
    let line_starts = compute_line_starts(content);
    let total_lines = line_starts.len().max(1);
    let preamble_start_line = byte_offset_to_line(&line_starts, body_offset);

    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(body, options).into_offset_iter();

    struct ActiveSection {
        anchor: String,
        title: String,
        level: u8,
        parent_anchor: Option<String>,
        text: String,
        non_code_text: String,
        explicit_links: Vec<ExplicitLink>,
        start_line: usize,
        end_line: usize,
    }

    let mut sections: Vec<ActiveSection> = vec![ActiveSection {
        anchor: String::new(),
        title: fallback_title.clone(),
        level: 0,
        parent_anchor: None,
        text: String::new(),
        non_code_text: String::new(),
        explicit_links: Vec::new(),
        start_line: preamble_start_line,
        end_line: total_lines,
    }];

    // Stack of (level, full_anchor)
    let mut heading_stack: Vec<(u8, String)> = Vec::new();
    // Used anchors to deduplicate identical sibling heading paths
    let mut seen_anchors: HashMap<String, usize> = HashMap::new();

    let mut in_heading = false;
    let mut current_heading_level: u8 = 1;
    let mut current_heading_start_line: usize = preamble_start_line;
    let mut current_heading_text = String::new();
    let mut in_code_block = false;
    let mut first_h1: Option<String> = None;

    for (event, range) in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = true;
                current_heading_level = heading_level_num(level);
                current_heading_start_line =
                    byte_offset_to_line(&line_starts, body_offset + range.start);
                current_heading_text.clear();
            }
            Event::End(TagEnd::Heading(_)) => {
                in_heading = false;
                let title = current_heading_text.trim().to_string();
                if current_heading_level == 1 && first_h1.is_none() && !title.is_empty() {
                    first_h1 = Some(title.clone());
                }

                // Close the previous section's line span right before this heading
                if let Some(prev) = sections.last_mut() {
                    prev.end_line = current_heading_start_line
                        .saturating_sub(1)
                        .max(prev.start_line);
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
                    start_line: current_heading_start_line,
                    end_line: total_lines,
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
                if !target.is_empty()
                    && !is_external_url(&target)
                    && let Some(sec) = sections.last_mut()
                {
                    sec.explicit_links.push(ExplicitLink {
                        raw_target: target,
                        kind: ExplicitLinkKind::Markdown,
                    });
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
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(TagEnd::Paragraph)
            | Event::End(TagEnd::Item) => {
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

    let file_title = first_h1
        .or_else(|| fm.title.clone())
        .unwrap_or(fallback_title);

    let mut aliases = fm.aliases;
    if let Some(ref fm_title) = fm.title
        && !fm_title.eq_ignore_ascii_case(&file_title)
        && !aliases.iter().any(|a| a.eq_ignore_ascii_case(fm_title))
    {
        aliases.push(fm_title.clone());
    }
    let frontmatter_tags = fm.tags;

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
    let mut parsed_sections: Vec<ParsedSection> = sections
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
                start_line: sec.start_line,
                end_line: sec.end_line.max(sec.start_line),
            }
        })
        .collect();

    // Attach frontmatter tags to the primary section so they participate in linking
    if !frontmatter_tags.is_empty()
        && let Some(primary) = parsed_sections.first_mut()
    {
        let mut tag_set: HashSet<String> = primary.tags.iter().cloned().collect();
        for t in &frontmatter_tags {
            tag_set.insert(t.clone());
        }
        let mut merged: Vec<String> = tag_set.into_iter().collect();
        merged.sort();
        primary.tags = merged;
    }

    ParsedFile {
        rel_path: rel_path.to_string(),
        title: file_title,
        aliases,
        frontmatter_tags,
        hash: file_hash,
        mtime_secs,
        mtime_nanos: 0,
        size_bytes,
        sections: parsed_sections,
    }
}

#[derive(Debug, Default)]
struct Frontmatter {
    title: Option<String>,
    aliases: Vec<String>,
    tags: Vec<String>,
}

fn parse_frontmatter(content: &str) -> (Frontmatter, &str, usize) {
    let mut fm = Frontmatter::default();
    let Some(rest) = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
    else {
        return (fm, content, 0);
    };
    let Some((yaml_block, body)) = find_frontmatter_end(rest) else {
        return (fm, content, 0);
    };
    let body_offset = content.len() - body.len();

    enum ListField {
        None,
        Aliases,
        Tags,
    }
    let mut active_list = ListField::None;

    for raw_line in yaml_block.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Handle YAML list item (`- value`)
        if let Some(item) = trimmed.strip_prefix("- ") {
            let cleaned = clean_yaml_scalar(item);
            if !cleaned.is_empty() {
                match active_list {
                    ListField::Aliases => fm.aliases.push(cleaned),
                    ListField::Tags => fm.tags.push(normalize_tag(&cleaned)),
                    ListField::None => {}
                }
            }
            continue;
        }

        // Top-level `key: value`
        if let Some((key, val)) = trimmed.split_once(':') {
            let key_lower = key.trim().to_lowercase();
            let val_trimmed = val.trim();
            match key_lower.as_str() {
                "title" => {
                    active_list = ListField::None;
                    let cleaned = clean_yaml_scalar(val_trimmed);
                    if !cleaned.is_empty() {
                        fm.title = Some(cleaned);
                    }
                }
                "alias" | "aliases" => {
                    if val_trimmed.is_empty() {
                        active_list = ListField::Aliases;
                    } else {
                        active_list = ListField::None;
                        for item in parse_yaml_inline_list(val_trimmed) {
                            if !item.is_empty() {
                                fm.aliases.push(item);
                            }
                        }
                    }
                }
                "tag" | "tags" => {
                    if val_trimmed.is_empty() {
                        active_list = ListField::Tags;
                    } else {
                        active_list = ListField::None;
                        for item in parse_yaml_inline_list(val_trimmed) {
                            let norm = normalize_tag(&item);
                            if !norm.is_empty() {
                                fm.tags.push(norm);
                            }
                        }
                    }
                }
                _ => {
                    active_list = ListField::None;
                }
            }
        }
    }

    // Deduplicate while preserving deterministic order
    let mut seen_aliases = HashSet::new();
    fm.aliases.retain(|a| seen_aliases.insert(a.to_lowercase()));
    fm.tags.retain(|t| !t.is_empty());
    fm.tags.sort();
    fm.tags.dedup();

    (fm, body, body_offset)
}

/// Locate a closing `---` delimiter that occupies its own line (allowing trailing spaces/tabs).
fn find_frontmatter_end(rest: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    while offset <= rest.len() {
        let line_end = rest[offset..]
            .find('\n')
            .map(|i| offset + i)
            .unwrap_or(rest.len());
        let line = rest[offset..line_end].trim_end_matches('\r');
        if line.trim_end_matches([' ', '\t']) == "---" {
            let yaml_block = &rest[..offset];
            let body = if line_end < rest.len() {
                &rest[line_end + 1..]
            } else {
                ""
            };
            return Some((yaml_block, body));
        }
        if line_end == rest.len() {
            break;
        }
        offset = line_end + 1;
    }
    None
}

fn clean_yaml_scalar(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].trim().to_string()
    } else {
        t.to_string()
    }
}

fn parse_yaml_inline_list(val: &str) -> Vec<String> {
    let inner = val
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(val);

    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in inner.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                current.push(ch);
            }
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            None if ch == ',' => {
                let cleaned = clean_yaml_scalar(&current);
                if !cleaned.is_empty() {
                    items.push(cleaned);
                }
                current.clear();
            }
            None => current.push(ch),
        }
    }
    let cleaned = clean_yaml_scalar(&current);
    if !cleaned.is_empty() {
        items.push(cleaned);
    }
    items
}

fn normalize_tag(raw: &str) -> String {
    raw.trim().trim_start_matches('#').to_lowercase()
}

fn compute_line_starts(content: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in content.bytes().enumerate() {
        if b == b'\n' && idx + 1 < content.len() {
            starts.push(idx + 1);
        }
    }
    starts
}

fn byte_offset_to_line(line_starts: &[usize], offset: usize) -> usize {
    match line_starts.binary_search(&offset) {
        Ok(i) => i + 1,
        Err(i) => i.max(1),
    }
}

/// Extract a 1-based inclusive line slice from raw file content.
pub fn extract_line_slice(content: &str, start_line: usize, end_line: usize) -> String {
    let start = start_line.max(1);
    let end = end_line.max(start);
    content
        .lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            let ln = idx + 1;
            if ln >= start && ln <= end {
                Some(line)
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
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
        assert_eq!(parsed.aliases, vec!["OAuth Notes"]);
        assert_eq!(parsed.sections[0].start_line, 4);
        assert_eq!(parsed.sections[0].end_line, 7);
        assert_eq!(parsed.sections[1].start_line, 8);
        assert_eq!(parsed.sections[2].start_line, 10);
        assert_eq!(parsed.sections[3].start_line, 14);
    }

    #[test]
    fn parses_frontmatter_aliases_tags_and_extracts_line_slices() {
        let md = r#"---
title: King Aurelius
aliases:
  - King Aurelius IV
  - "The Sunken Monarch"
tags: [Royalty, #History]
---
# Reign of King Aurelius IV

First section body.

## Legacy

Second section body.
"#;
        let parsed = parse_markdown_str("history/aurelius.md", md, 0, md.len() as u64);
        assert_eq!(parsed.title, "Reign of King Aurelius IV");
        assert_eq!(
            parsed.aliases,
            vec!["King Aurelius IV", "The Sunken Monarch", "King Aurelius"]
        );
        assert_eq!(parsed.frontmatter_tags, vec!["history", "royalty"]);
        assert_eq!(parsed.sections[0].tags, vec!["history", "royalty"]);
        let slice = extract_line_slice(
            md,
            parsed.sections[1].start_line,
            parsed.sections[1].end_line,
        );
        assert!(slice.starts_with("## Legacy"));
        assert!(slice.contains("Second section body."));
    }

    #[test]
    fn frontmatter_requires_standalone_closing_delimiter_and_handles_quoted_commas() {
        let md = "---\ntitle: \"Alpha, Beta\"\naliases: [\"Smith, John\", 'Doe, Jane']\nnote: ---not-a-delimiter\n---\n# Heading\n\nBody text.\n";
        let parsed = parse_markdown_str("notes/test.md", md, 0, md.len() as u64);
        assert_eq!(parsed.title, "Heading");
        assert_eq!(
            parsed.aliases,
            vec!["Smith, John", "Doe, Jane", "Alpha, Beta"]
        );
    }

    #[test]
    fn normalize_rel_path_strips_curdir_components() {
        let root = Path::new("/tmp/vault");
        let rel = normalize_rel_path(root, &root.join("./notes/./a.md")).unwrap();
        assert_eq!(rel, "notes/a.md");
    }
}
