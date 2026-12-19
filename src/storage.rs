use crate::config::{CACHE_DIR, CONFIG_FILE, Config, SHADOW_DIR};
use crate::parser::{ParsedFile, normalize_rel_path, parse_markdown_file};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use walkdir::WalkDir;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically write `bytes` to `path` via a sibling temporary file + rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp-{pid}-{seq}"));
    if let Err(err) = fs::write(&tmp_path, bytes) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

pub const SHADOW_SCHEMA_VERSION: u32 = 1;
pub const CROSS_SHADOW_FILE: &str = "_cross.json";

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

/// Cross-project shadow links stored in parent `.shadow-md/_cross.json`.
/// Keys are parent-vault-relative file paths; link targets are parent-vault-relative node IDs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossProjectShadow {
    pub version: u32,
    #[serde(default)]
    pub files: BTreeMap<String, FileShadow>,
}

impl Default for CrossProjectShadow {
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
    if let Some(last) = parts.last_mut()
        && let Some(stripped) = last.strip_suffix(".json")
    {
        *last = stripped.to_string();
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
    atomic_write(&path, format!("{json}\n").as_bytes())?;
    Ok(())
}

/// Collect `(path, rel_folder)` for every mirrored per-folder shadow `.json` under `.shadow-md/`.
fn walk_folder_shadow_files(vault_root: &Path) -> Result<Vec<(PathBuf, String)>> {
    let shadow_root = Config::shadow_root(vault_root);
    let mut results = Vec::new();
    if !shadow_root.exists() {
        return Ok(results);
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
        if name == CONFIG_FILE
            || name == ".gitignore"
            || name == CROSS_SHADOW_FILE
            || name.starts_with('.')
            || !name.ends_with(".json")
        {
            continue;
        }
        let rel_folder = shadow_path_to_rel_folder(vault_root, entry.path())?;
        results.push((entry.into_path(), rel_folder));
    }
    Ok(results)
}

/// Load all mirrored per-folder shadow files from `.shadow-md/`.
pub fn load_all_folder_shadows(vault_root: &Path) -> Result<BTreeMap<String, FolderShadow>> {
    let mut map = BTreeMap::new();
    for (path, rel_folder) in walk_folder_shadow_files(vault_root)? {
        let raw = fs::read_to_string(&path)?;
        let shadow: FolderShadow = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse {}", path.display()))?;
        map.insert(rel_folder, shadow);
    }
    Ok(map)
}

pub fn cross_shadow_path(vault_root: &Path) -> PathBuf {
    Config::shadow_root(vault_root).join(CROSS_SHADOW_FILE)
}

pub fn load_cross_shadow(vault_root: &Path) -> Result<CrossProjectShadow> {
    let path = cross_shadow_path(vault_root);
    if !path.exists() {
        return Ok(CrossProjectShadow::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed to read cross-project shadow {}", path.display()))?;
    let shadow: CrossProjectShadow = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse cross-project shadow {}", path.display()))?;
    Ok(shadow)
}

pub fn save_cross_shadow(vault_root: &Path, shadow: &CrossProjectShadow) -> Result<()> {
    let path = cross_shadow_path(vault_root);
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
    atomic_write(&path, format!("{json}\n").as_bytes())?;
    Ok(())
}

/// Returns true if `dir` is itself a shadow-md project (contains a `.shadow-md/` directory).
pub fn is_subproject_dir(dir: &Path) -> bool {
    dir.join(SHADOW_DIR).is_dir()
}

/// Returns true if `rel_path` equals `subproject` or lies inside `subproject/`.
pub fn path_is_in_subproject(rel_path: &str, subproject: &str) -> bool {
    rel_path == subproject || rel_path.starts_with(&format!("{subproject}/"))
}

/// Discover direct sub-projects under `vault_root` (any descendant directory containing `.shadow-md/`).
/// Stops descending into discovered sub-projects so nested sub-projects are owned recursively by their parent.
pub fn discover_subprojects(vault_root: &Path, cfg: &Config) -> Result<Vec<String>> {
    let ignore: BTreeSet<&str> = cfg.ignore_dirs.iter().map(|s| s.as_str()).collect();
    let mut subprojects = Vec::new();
    let mut it = WalkDir::new(vault_root).into_iter();
    while let Some(entry) = it.next() {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }
        if !entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if ignore.contains(name.as_ref()) {
            it.skip_current_dir();
            continue;
        }
        if is_subproject_dir(entry.path()) {
            let rel = normalize_rel_path(vault_root, entry.path())?;
            subprojects.push(rel);
            it.skip_current_dir();
        }
    }
    subprojects.sort();
    Ok(subprojects)
}

/// Remove any mirrored shadow `.json` files in `vault_root/.shadow-md/` that belong to
/// folders now owned by a discovered sub-project.
pub fn prune_subproject_shadow_files(
    vault_root: &Path,
    subprojects: &[String],
) -> Result<Vec<String>> {
    if subprojects.is_empty() {
        return Ok(Vec::new());
    }
    let shadow_root = Config::shadow_root(vault_root);
    if !shadow_root.exists() {
        return Ok(Vec::new());
    }
    let mut pruned = Vec::new();
    let to_remove: Vec<(PathBuf, String)> = walk_folder_shadow_files(vault_root)?
        .into_iter()
        .filter(|(_, rel_folder)| {
            subprojects
                .iter()
                .any(|sp| path_is_in_subproject(rel_folder, sp))
        })
        .collect();

    for (path, rel_folder) in to_remove {
        if fs::remove_file(&path).is_ok() {
            pruned.push(format!(".shadow-md/{rel_folder}.json"));
            // Clean up any empty intermediate directories inside .shadow-md/
            let mut cur = path.parent();
            while let Some(dir) = cur {
                if dir == shadow_root {
                    break;
                }
                if fs::remove_dir(dir).is_err() {
                    break;
                }
                cur = dir.parent();
            }
        }
    }

    Ok(pruned)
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
    atomic_write(&path, json.as_bytes())?;
    Ok(())
}

/// Discover all `.md` files owned directly by `vault_root`
/// (respecting `cfg.ignore_dirs` and skipping child sub-projects that have their own `.shadow-md/`).
pub fn discover_markdown_files(vault_root: &Path, cfg: &Config) -> Result<Vec<PathBuf>> {
    let ignore: BTreeSet<&str> = cfg.ignore_dirs.iter().map(|s| s.as_str()).collect();
    let mut files = Vec::new();
    for entry in WalkDir::new(vault_root).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let name = e.file_name().to_string_lossy();
        if e.file_type().is_dir() && (ignore.contains(name.as_ref()) || is_subproject_dir(e.path()))
        {
            return false;
        }
        true
    }) {
        let entry = entry?;
        if entry.file_type().is_file()
            && let Some(ext) = entry.path().extension()
            && ext.eq_ignore_ascii_case("md")
        {
            files.push(entry.into_path());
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
        let (mtime_secs, mtime_nanos) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos()))
            .unwrap_or((0, 0));
        let size = meta.len();

        let needs_reparse = force_paths.contains(&rel_path)
            || match cache.files.get(&rel_path) {
                Some(cached) => {
                    cached.mtime_secs != mtime_secs
                        || cached.mtime_nanos != mtime_nanos
                        || cached.size_bytes != size
                        || cached.sections.iter().any(|s| s.start_line == 0)
                }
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

    let cache_path = Config::cache_dir(vault_root).join("index.json");
    if !reparsed.is_empty() || !removed.is_empty() || !cache_path.exists() {
        save_cache(vault_root, &cache)?;
    }
    Ok((cache, reparsed, removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn shadow_path_roundtrips_root_and_nested_folders() {
        let root = Path::new("/tmp/vault");
        let root_shadow = folder_shadow_path(root, "");
        assert_eq!(shadow_path_to_rel_folder(root, &root_shadow).unwrap(), "");

        let nested_shadow = folder_shadow_path(root, "projects/auth");
        assert_eq!(
            shadow_path_to_rel_folder(root, &nested_shadow).unwrap(),
            "projects/auth"
        );
    }

    #[test]
    fn atomic_write_replaces_content_without_leaving_temp_files() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("nested/data.json");
        atomic_write(&target, b"{\"v\":1}\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":1}\n");

        atomic_write(&target, b"{\"v\":2}\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":2}\n");

        let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(entries.len(), 1);
    }
}
