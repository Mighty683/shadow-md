use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const SHADOW_DIR: &str = ".shadow-md";
pub const CONFIG_FILE: &str = "config.toml";
pub const CACHE_DIR: &str = ".cache";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Active linking strategy: "lexical" (Strategy A) or "hybrid" (Strategy C, requires embeddings)
    pub strategy: String,
    /// Opt-in flag for local embeddings (Strategy C)
    pub embeddings: bool,
    /// Local embedding model when Strategy C is enabled:
    /// "paraphrase-ml-minilm-q" | "multilingual-e5-small" | "multilingual-e5-base" | "bge-m3"
    pub embedding_model: String,
    /// Maximum outgoing shadow links stored per section
    pub max_links_per_section: usize,
    /// Minimum normalized score [0.0..1.0] required to emit a shadow link
    pub min_link_score: f64,
    /// Relative drop-off gate [0.0..1.0]: drop Pass 1 links scoring below (top_score * min_relative_score).
    /// Set to 0.0 to disable relative pruning.
    pub min_relative_score: f64,
    /// Bonus multiplier for cross-folder links (encourages bridging different folders)
    pub cross_folder_bonus: f64,
    /// Directory names to skip when scanning the vault
    pub ignore_dirs: Vec<String>,
    /// Allow automatic shadow links across all sub-projects (default: false — isolated)
    pub cross_project_links: bool,
    /// Specific groups of projects allowed to cross-link with each other (use "." or "" for root files)
    pub cross_project_groups: Vec<Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            strategy: "lexical".to_string(),
            embeddings: false,
            embedding_model: "paraphrase-ml-minilm-q".to_string(),
            max_links_per_section: 5,
            min_link_score: 0.20,
            min_relative_score: 0.45,
            cross_folder_bonus: 1.25,
            ignore_dirs: vec![
                ".git".to_string(),
                SHADOW_DIR.to_string(),
                "node_modules".to_string(),
                "target".to_string(),
            ],
            cross_project_links: false,
            cross_project_groups: Vec::new(),
        }
    }
}

impl Config {
    pub fn shadow_root(vault_root: &Path) -> PathBuf {
        vault_root.join(SHADOW_DIR)
    }

    pub fn config_path(vault_root: &Path) -> PathBuf {
        Self::shadow_root(vault_root).join(CONFIG_FILE)
    }

    pub fn cache_dir(vault_root: &Path) -> PathBuf {
        Self::shadow_root(vault_root).join(CACHE_DIR)
    }

    pub fn load_or_default(vault_root: &Path) -> Result<Self> {
        let path = Self::config_path(vault_root);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let mut cfg: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML config at {}", path.display()))?;
        cfg.reconcile_strategy();
        Ok(cfg)
    }

    /// Keep `strategy` and `embeddings` consistent if a user edited only one of them in `config.toml`.
    pub fn reconcile_strategy(&mut self) {
        if self.strategy.eq_ignore_ascii_case("hybrid") {
            self.embeddings = true;
            self.strategy = "hybrid".to_string();
        } else if self.embeddings {
            self.strategy = "hybrid".to_string();
        }
    }

    pub fn save(&self, vault_root: &Path) -> Result<()> {
        let shadow_root = Self::shadow_root(vault_root);
        fs::create_dir_all(&shadow_root)?;
        fs::create_dir_all(Self::cache_dir(vault_root))?;

        // Ensure .shadow-md/.gitignore ignores .cache/
        let gitignore_path = shadow_root.join(".gitignore");
        if !gitignore_path.exists() {
            crate::storage::atomic_write(&gitignore_path, b".cache/\n")?;
        }

        let toml_str = toml::to_string_pretty(self)?;
        crate::storage::atomic_write(&Self::config_path(vault_root), toml_str.as_bytes())?;
        Ok(())
    }

    /// Normalize a project selector from config ("." or "" -> "", trim leading/trailing slashes).
    fn normalize_project_id(raw: &str) -> String {
        let trimmed = raw.trim().trim_matches('/');
        if trimmed == "." {
            String::new()
        } else {
            trimmed.to_string()
        }
    }

    /// Returns true if any cross-project linking is configured (either globally or via groups).
    pub fn has_any_cross_project_linking(&self) -> bool {
        self.cross_project_links || self.cross_project_groups.iter().any(|g| g.len() >= 2)
    }

    /// Check whether two projects ("" for parent root, or sub-project relative path like "Praca")
    /// are allowed to create automatic shadow links with each other.
    pub fn projects_can_cross_link(&self, proj_a: &str, proj_b: &str) -> bool {
        let a = Self::normalize_project_id(proj_a);
        let b = Self::normalize_project_id(proj_b);
        if a == b {
            return true;
        }
        if self.cross_project_links {
            return true;
        }
        for group in &self.cross_project_groups {
            let mut has_a = false;
            let mut has_b = false;
            for entry in group {
                let norm = Self::normalize_project_id(entry);
                if norm == a {
                    has_a = true;
                }
                if norm == b {
                    has_b = true;
                }
            }
            if has_a && has_b {
                return true;
            }
        }
        false
    }

    /// Derive a fresh sub-project config inheriting linker settings from the parent.
    pub fn for_child_subproject(&self) -> Self {
        Self {
            strategy: self.strategy.clone(),
            embeddings: self.embeddings,
            embedding_model: self.embedding_model.clone(),
            max_links_per_section: self.max_links_per_section,
            min_link_score: self.min_link_score,
            min_relative_score: self.min_relative_score,
            cross_folder_bonus: self.cross_folder_bonus,
            ignore_dirs: self.ignore_dirs.clone(),
            cross_project_links: false,
            cross_project_groups: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_can_cross_link_normalizes_root_and_slashes() {
        let cfg = Config {
            cross_project_groups: vec![vec![".".to_string(), "/Praca/".to_string()]],
            ..Default::default()
        };
        assert!(cfg.has_any_cross_project_linking());
        assert!(cfg.projects_can_cross_link("", "Praca"));
        assert!(cfg.projects_can_cross_link("Praca/", "."));
        assert!(cfg.projects_can_cross_link("Private", "Private"));
        assert!(!cfg.projects_can_cross_link("Praca", "Private"));
    }

    #[test]
    fn reconcile_strategy_keeps_strategy_and_embeddings_in_sync() {
        let mut cfg = Config {
            strategy: "hybrid".to_string(),
            embeddings: false,
            ..Default::default()
        };
        cfg.reconcile_strategy();
        assert!(cfg.embeddings);
        assert_eq!(cfg.strategy, "hybrid");

        let mut cfg2 = Config {
            strategy: "lexical".to_string(),
            embeddings: true,
            ..Default::default()
        };
        cfg2.reconcile_strategy();
        assert!(cfg2.embeddings);
        assert_eq!(cfg2.strategy, "hybrid");
    }
}
