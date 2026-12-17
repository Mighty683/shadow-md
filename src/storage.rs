use crate::config::{Config, CACHE_DIR, CONFIG_FILE};
use crate::parser::{normalize_rel_path, parse_markdown_file, ParsedFile};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const SHADOW_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShadowLink {
    /// Vault-relative target node ID, e.g. "notes/security.md#jwt-expiry"
    pub to: String,
    /// Confidence score in [0.0, 1.0]
    pub score: f64,
    /// Strategy that created this link ("lexical" or "hybrid")
    pub strategy: String,
    /// Short human/agent-readable explanation of why this edge exists
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionShadow {
    pub hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ShadowLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileShadow {
    pub hash: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sections: BTreeMap<String, SectionShadow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderShadow {
    pub version: u32,
    #[serde(default)]
    pub files: BTreeMap<String, FileShadow>,
}

impl Default for FolderShadow {
    fn default() -> Self {
        Self {
            version: SHADOW_SCHEMA_VERSION,
            files: BTreeMap::new(),
        }
    }
}

/// Ephemeral local cache stored in .shadow-md/.cache/index.json (gitignored)
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultCache {
    pub files: BTreeMap<String, ParsedFile>,
}

/// Split "projects/auth/oauth.md" into ("projects/auth", "oauth.md").
/// Root files like "README.md" split into ("", "README.md").
pub fn split_folder_and_name(rel_path: &str) -> (&str, &str) {
    match rel_path.rsplit_once('/') {
        Some((dir, file)) => (dir, file),
        None => ("", rel_path),
    }
}

/// Map a vault-relative folder path to its mirrored shadow file path under `.shadow-md/`.
pub fn folder_shadow_path(vault_root: &Path, rel_folder: &str) -> PathBuf {
    let shadow_root = Config::shadow_root(vault_root);
    if rel_folder.is_empty() {
        shadow_root.join("_root.json")
    } else {
        shadow_root.join(format!("{rel_folder}.json"))
    }
}

/// Reverse map a `.shadow-md/**/*.json` file path back to its vault-relative folder string.
pub fn shadow_path_to_rel_folder(vault_root: &Path, shadow_file: &Path) -> Result<String> {
    let shadow_root = Config::shadow_root(vault_root);
    let rel = shadow_file.strip_prefix(&shadow_root).with_context(|| {
        format!(
            "{} is not inside {}",
            shadow_file.display(),
            shadow_root.display()
        )
    })?;
    let mut parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if let Some(last) = parts.last_mut() {
        if let Some(stripped) = last.strip_suffix(".json") {
            *last = stripped.to_string();
        }
    }
    let joined = parts.join("/");
    if joined == "_root" {
        Ok(String::new())
    } else {
        Ok(joined)
    }
}

pub fn load_folder_shadow(vault_root: &Path, rel_folder: &str) -> Result<FolderShadow> {
    let path = folder_shadow_path(vault_root, rel_folder);
    if !path.exists() {
        return Ok(FolderShadow::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed to read shadow file {}", path.display()))?;
    let shadow: FolderShadow = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse shadow file {}", path.display()))?;
    Ok(shadow)
}

pub fn save_folder_shadow(
    vault_root: &Path,
    rel_folder: &str,
    shadow: &FolderShadow,
) -> Result<()> {
    let path = folder_shadow_path(vault_root, rel_folder);
    if shadow.files.is_empty() {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(shadow)?;
    fs::write(&path, format!("{json}\n"))?;
    Ok(())
}

/// Load all mirrored per-folder shadow files from `.shadow-md/`.
pub fn load_all_folder_shadows(vault_root: &Path) -> Result<BTreeMap<String, FolderShadow>> {
    let shadow_root = Config::shadow_root(vault_root);
    let mut map = BTreeMap::new();
    if !shadow_root.exists() {
        return Ok(map);
    }
    for entry in WalkDir::new(&shadow_root).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        name != CACHE_DIR
    }) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name == CONFIG_FILE || name == ".gitignore" || !name.ends_with(".json") {
            continue;
        }
        let rel_folder = shadow_path_to_rel_folder(vault_root, entry.path())?;
        let raw = fs::read_to_string(entry.path())?;
        let shadow: FolderShadow = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse {}", entry.path().display()))?;
        map.insert(rel_folder, shadow);
    }
    Ok(map)
}

pub fn load_cache(vault_root: &Path) -> VaultCache {
    let path = Config::cache_dir(vault_root).join("index.json");
    if !path.exists() {
        return VaultCache::default();
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_cache(vault_root: &Path, cache: &VaultCache) -> Result<()> {
    let dir = Config::cache_dir(vault_root);
    fs::create_dir_all(&dir)?;
    let path = dir.join("index.json");
    let json = serde_json::to_string(cache)?;
    fs::write(&path, json)?;
    Ok(())
}

/// Discover all `.md` files in the vault (respecting `cfg.ignore_dirs`).
pub fn discover_markdown_files(vault_root: &Path, cfg: &Config) -> Result<Vec<PathBuf>> {
    let ignore: BTreeSet<&str> = cfg.ignore_dirs.iter().map(|s| s.as_str()).collect();
    let mut files = Vec::new();
    for entry in WalkDir::new(vault_root).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let name = e.file_name().to_string_lossy();
        if e.file_type().is_dir() && ignore.contains(name.as_ref()) {
            return false;
        }
        true
    }) {
        let entry = entry?;
        if entry.file_type().is_file() {
            if let Some(ext) = entry.path().extension() {
                if ext.eq_ignore_ascii_case("md") {
                    files.push(entry.into_path());
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Refresh the vault cache for all `.md` files (using mtime + size fast skip),
/// or force-reparse specific target paths.
pub fn sync_vault_cache(
    vault_root: &Path,
    cfg: &Config,
    force_paths: &BTreeSet<String>,
) -> Result<(VaultCache, Vec<String>, Vec<String>)> {
    let mut cache = load_cache(vault_root);
    let md_files = discover_markdown_files(vault_root, cfg)?;

    let mut present_rel_paths = BTreeSet::new();
    let mut reparsed = Vec::new();

    for full_path in md_files {
        let rel_path = normalize_rel_path(vault_root, &full_path)?;
        present_rel_paths.insert(rel_path.clone());

        let meta = fs::metadata(&full_path)?;
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let size = meta.len();

        let needs_reparse = force_paths.contains(&rel_path)
            || match cache.files.get(&rel_path) {
                Some(cached) => cached.mtime_secs != mtime || cached.size_bytes != size,
                None => true,
            };

        if needs_reparse {
            let parsed = parse_markdown_file(vault_root, &full_path)?;
            cache.files.insert(rel_path.clone(), parsed);
            reparsed.push(rel_path);
        }
    }

    let removed: Vec<String> = cache
        .files
        .keys()
        .filter(|k| !present_rel_paths.contains(*k))
        .cloned()
        .collect();

    for rem in &removed {
        cache.files.remove(rem);
    }

    save_cache(vault_root, &cache)?;
    Ok((cache, reparsed, removed))
}
