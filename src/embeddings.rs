use crate::config::Config;
use crate::parser::ParsedFile;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub id: &'static str,
    pub needs_e5_prefix: bool,
    pub cos_floor: f64,
    pub cos_ceil: f64,
    pub max_chars: usize,
}

impl ModelSpec {
    pub fn from_name(name: &str) -> Result<Self> {
        match name.trim().to_lowercase().as_str() {
            "paraphrase-ml-minilm-q" | "paraphrase-ml-minilm" => Ok(Self {
                id: "paraphrase-ml-minilm-q",
                needs_e5_prefix: false,
                cos_floor: 0.55,
                cos_ceil: 0.86,
                max_chars: 1500,
            }),
            "multilingual-e5-small" | "e5-small" => Ok(Self {
                id: "multilingual-e5-small",
                needs_e5_prefix: true,
                cos_floor: 0.85,
                cos_ceil: 0.95,
                max_chars: 1500,
            }),
            "multilingual-e5-base" | "e5-base" => Ok(Self {
                id: "multilingual-e5-base",
                needs_e5_prefix: true,
                cos_floor: 0.84,
                cos_ceil: 0.94,
                max_chars: 1500,
            }),
            "bge-m3" => Ok(Self {
                id: "bge-m3",
                needs_e5_prefix: false,
                cos_floor: 0.60,
                cos_ceil: 0.88,
                max_chars: 6000,
            }),
            other => bail!(
                "unsupported embedding_model '{other}'. Supported: \
                 paraphrase-ml-minilm-q, multilingual-e5-small, multilingual-e5-base, bge-m3"
            ),
        }
    }

    pub fn normalize_cosine(&self, cos: f64) -> f64 {
        let span = (self.cos_ceil - self.cos_floor).max(0.01);
        ((cos - self.cos_floor) / span).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct EmbeddingCache {
    pub model: String,
    /// Map of section content_hash -> embedding vector
    pub vectors: HashMap<String, Vec<f32>>,
}

impl EmbeddingCache {
    fn cache_path(vault_root: &Path, model_id: &str) -> PathBuf {
        Config::cache_dir(vault_root).join(format!("embeddings-{model_id}.json"))
    }

    pub fn load(vault_root: &Path, model_id: &str) -> Self {
        let path = Self::cache_path(vault_root, model_id);
        if !path.exists() {
            return Self {
                model: model_id.to_string(),
                vectors: HashMap::new(),
            };
        }
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .filter(|c| c.model == model_id)
            .unwrap_or_else(|| Self {
                model: model_id.to_string(),
                vectors: HashMap::new(),
            })
    }

    pub fn save(&self, vault_root: &Path) -> Result<()> {
        let dir = Config::cache_dir(vault_root);
        fs::create_dir_all(&dir)?;
        let path = Self::cache_path(vault_root, &self.model);
        let json = serde_json::to_string(self)?;
        crate::storage::atomic_write(&path, json.as_bytes())?;
        Ok(())
    }
}

pub fn cosine_sim(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = x as f64;
        let yf = y as f64;
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    if na > 0.0 && nb > 0.0 {
        dot / (na.sqrt() * nb.sqrt())
    } else {
        0.0
    }
}

#[cfg(feature = "embeddings")]
fn shared_model_cache_dir(vault_root: &Path) -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".cache")
            .join("shadow-md")
            .join("models")
    } else {
        Config::cache_dir(vault_root).join("models")
    }
}

#[cfg(feature = "embeddings")]
pub fn ensure_section_embeddings(
    vault_root: &Path,
    files: &BTreeMap<String, ParsedFile>,
    spec: ModelSpec,
) -> Result<EmbeddingCache> {
    use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};

    let fe_model = match spec.id {
        "paraphrase-ml-minilm-q" => EmbeddingModel::ParaphraseMLMiniLML12V2Q,
        "multilingual-e5-small" => EmbeddingModel::MultilingualE5Small,
        "multilingual-e5-base" => EmbeddingModel::MultilingualE5Base,
        "bge-m3" => EmbeddingModel::BGEM3,
        other => bail!("unmapped fastembed model: {other}"),
    };

    let mut cache = EmbeddingCache::load(vault_root, spec.id);

    // Collect only missing section hashes so incremental updates embed only changed sections
    let mut missing_hashes: Vec<String> = Vec::new();
    let mut missing_texts: Vec<String> = Vec::new();
    let mut queued: std::collections::HashSet<String> = std::collections::HashSet::new();

    for file in files.values() {
        for sec in &file.sections {
            if sec.text.trim().is_empty() {
                continue;
            }
            if !cache.vectors.contains_key(&sec.hash) && queued.insert(sec.hash.clone()) {
                let snippet: String = sec.text.chars().take(spec.max_chars).collect();
                let passage = if spec.needs_e5_prefix {
                    format!("passage: {} - {}", file.title, snippet)
                } else {
                    format!("{} - {}", file.title, snippet)
                };
                missing_hashes.push(sec.hash.clone());
                missing_texts.push(passage);
            }
        }
    }

    if !missing_texts.is_empty() {
        let model_dir = shared_model_cache_dir(vault_root);
        fs::create_dir_all(&model_dir)?;
        let mut model = TextEmbedding::try_new(
            TextInitOptions::new(fe_model)
                .with_cache_dir(model_dir)
                .with_show_download_progress(true),
        )?;

        let vecs = model.embed(missing_texts, Some(64))?;
        for (h, v) in missing_hashes.into_iter().zip(vecs.into_iter()) {
            cache.vectors.insert(h, v);
        }
        cache.save(vault_root)?;
    }

    Ok(cache)
}

#[cfg(not(feature = "embeddings"))]
pub fn ensure_section_embeddings(
    _vault_root: &Path,
    _files: &BTreeMap<String, ParsedFile>,
    _spec: ModelSpec,
) -> Result<EmbeddingCache> {
    bail!("embeddings support is disabled in this binary. Rebuild with `--features embeddings`.")
}
