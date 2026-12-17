use crate::config::{Config, SHADOW_DIR};
use crate::linker::run_update;
use crate::parser::normalize_rel_path;
use crate::storage::is_subproject_dir;
use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SubprojectCreateReport {
    pub created: Vec<String>,
    pub already_subprojects: Vec<String>,
    pub parent_updated: bool,
}

#[derive(Debug, Clone)]
pub struct SubprojectRemoveReport {
    pub removed: Vec<String>,
    pub parent_updated: bool,
}

/// Create sub-projects out of existing folders inside `vault_root` (also used to split an existing
/// project into isolated sub-divisions). Each sub-project gets its own `<folder>/.shadow-md/`,
/// and if the parent vault is already initialized, its shadow graph is adjusted automatically.
pub fn create_subprojects(
    vault_root: &Path,
    cfg: &Config,
    paths: &[PathBuf],
    all_top_level: bool,
) -> Result<SubprojectCreateReport> {
    let vault_canon = vault_root
        .canonicalize()
        .unwrap_or_else(|_| vault_root.to_path_buf());
    let ignore: BTreeSet<&str> = cfg.ignore_dirs.iter().map(|s| s.as_str()).collect();

    let mut targets: Vec<PathBuf> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();

    if all_top_level {
        let mut entries: Vec<PathBuf> = fs::read_dir(&vault_canon)
            .with_context(|| format!("failed to read directory {}", vault_canon.display()))?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .map(|e| e.path())
            .collect();
        entries.sort();

        for dir in entries {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if ignore.contains(name.as_str()) {
                continue;
            }
            let canon = dir.canonicalize().unwrap_or(dir);
            if seen.insert(canon.clone()) {
                targets.push(canon);
            }
        }
    }

    for p in paths {
        let abs = if p.is_absolute() {
            p.clone()
        } else {
            vault_canon.join(p)
        };
        if !abs.exists() {
            bail!("folder does not exist: {}", abs.display());
        }
        if !abs.is_dir() {
            bail!("sub-project target must be a directory: {}", abs.display());
        }
        let canon = abs.canonicalize().unwrap_or(abs);
        if canon == vault_canon {
            bail!("cannot create a sub-project from the vault root itself");
        }
        if !canon.starts_with(&vault_canon) {
            bail!(
                "sub-project path {} is outside vault root {}",
                canon.display(),
                vault_canon.display()
            );
        }
        if seen.insert(canon.clone()) {
            targets.push(canon);
        }
    }

    if targets.is_empty() {
        bail!("no target folders specified (pass folder paths or --all)");
    }

    let mut created = Vec::new();
    let mut already_subprojects = Vec::new();

    for target_dir in targets {
        let rel = normalize_rel_path(&vault_canon, &target_dir)?;
        if is_subproject_dir(&target_dir) {
            already_subprojects.push(rel);
            continue;
        }
        let sub_cfg = cfg.for_child_subproject();
        sub_cfg.save(&target_dir)?;
        run_update(&target_dir, &sub_cfg, None)?;
        created.push(rel);
    }

    let parent_updated = if !created.is_empty() && Config::shadow_root(&vault_canon).is_dir() {
        run_update(&vault_canon, cfg, None)?;
        true
    } else {
        false
    };

    Ok(SubprojectCreateReport {
        created,
        already_subprojects,
        parent_updated,
    })
}

/// Remove sub-project status from one or more folders by deleting their nested `.shadow-md/`
/// directories and re-absorbing their files into the parent project (if initialized).
pub fn remove_subprojects(
    vault_root: &Path,
    cfg: &Config,
    paths: &[PathBuf],
) -> Result<SubprojectRemoveReport> {
    if paths.is_empty() {
        bail!("no sub-project folder paths specified");
    }

    let vault_canon = vault_root
        .canonicalize()
        .unwrap_or_else(|_| vault_root.to_path_buf());

    let mut removed = Vec::new();

    for p in paths {
        let abs = if p.is_absolute() {
            p.clone()
        } else {
            vault_canon.join(p)
        };
        if !abs.exists() || !abs.is_dir() {
            bail!("folder does not exist: {}", abs.display());
        }
        let canon = abs.canonicalize().unwrap_or(abs);
        if canon == vault_canon {
            bail!("cannot remove the vault root itself as a sub-project");
        }
        if !canon.starts_with(&vault_canon) {
            bail!(
                "sub-project path {} is outside vault root {}",
                canon.display(),
                vault_canon.display()
            );
        }
        let rel = normalize_rel_path(&vault_canon, &canon)?;
        let shadow_dir = canon.join(SHADOW_DIR);
        if !shadow_dir.is_dir() {
            bail!("'{rel}' is not a sub-project (no {SHADOW_DIR}/ directory found)");
        }
        fs::remove_dir_all(&shadow_dir).with_context(|| {
            format!("failed to remove sub-project shadow directory {}", shadow_dir.display())
        })?;
        removed.push(rel);
    }

    let parent_updated = if !removed.is_empty() && Config::shadow_root(&vault_canon).is_dir() {
        run_update(&vault_canon, cfg, None)?;
        true
    } else {
        false
    };

    Ok(SubprojectRemoveReport {
        removed,
        parent_updated,
    })
}
