# ADR-0003: Linking Strategy — Deterministic Graph/Lexical Default vs. Optional Embeddings

- **Status:** Accepted (Iterating)
- **Date:** 2026-12-17

## Context

`shadow-md` must automatically infer cross-note and cross-section links in plain Markdown vaults without relying on an external LLM. We need to balance three competing goals:
1. **Recall:** Rediscovering real conceptual connections that a human would manually link.
2. **Graph Cleanliness (Precision / Low Noise):** Avoiding dense "hairball" graphs full of spurious links.
3. **Speed & Portability:** Fast cold scans, millisecond incremental updates, and zero mandatory model downloads.

## Benchmark Findings (v0.1 Evaluation)

To evaluate strategies objectively, we tested against a real 120-file bilingual (English + Polish) vault by comparing tool-generated shadow links on an unlinked/metadata-stripped copy against the ground-truth explicit human links (**104 directed / 98 undirected** file pairs):

| Engine | Cold Run (120 files) | Warm Single-File Update | Directed Recall | Undirected Recall | Shadow File Pairs Generated |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **v0.1 Simple Lexical** | **0.57s** | **11ms** | 92.3% (96/104) | 91.8% (90/98) | **355** |
| **Option 1 Graph-Native** (BM25F + stemming + bigrams + 2-hop Adamic-Adar) | **0.86s** | ~15ms | 89.4% (93/104) | 88.8% (87/98) | 451 (121 via 2-hop) |
| **Strategy C Hybrid** (Lexical + `MultilingualE5Small` ONNX) | 37.8s (incl. model download) | **22ms** (hash-cached) | **95.2%** (99/104) | **95.9%** (94/98) | 761 (2.1× denser) |

### Key Observations

- **Dense embeddings alone over-connect:** `MultilingualE5Small` improved undirected recall by +4.1% (+4 links, primarily conceptual/inflected matches with low lexical overlap), but more than doubled total file pairs (761 vs. 355) due to tight cosine clustering (`0.78–0.94`) and added heavy cold-start cost.
- **Deterministic bug fixes matter more than raw model size:** Switching from raw substring matching to word-boundary token matching, adding lightweight English/Polish inflectional stemming, and relative-IDF gating eliminated substring and generic-heading false positives immediately.
- **Unconstrained 2-hop link prediction adds noise:** Adding 2-hop Adamic-Adar links globally increased pair count (355 → 451) while stricter single-word IDF thresholds dropped a few legitimate short-acronym links.

## Decision

1. **Keep Deterministic Linking as the Default:** Zero-ML linking remains the default strategy for `shadow-md` (sub-second cold runs, deterministic output, no model downloads).
2. **Keep Local Embeddings Strictly Opt-In (`--embeddings` + Configurable `embedding_model`):** Embeddings remain behind `--features embeddings` and a runtime flag/config option (`embedding_model` configurable per vault with per-model hash caching in `.shadow-md/.cache/`).
3. **Next Iteration Direction:** Combine the sparse, high-recall lexical core with word-boundary matching + stemming, and restrict heavier signals (2-hop graph prediction or optional embeddings) to targeted roles such as orphan/low-degree rescue, candidate reranking, or query-time `locate` expansion—avoiding global graph bloat.

## Consequences

- **Positive:** Out-of-the-box CLI stays fast, offline, and reproducible while preserving an A/B-testable architecture for future tuning (e.g., community detection, calibrated thresholds, and alternative multilingual embedding models).
- **Negative:** Purely conceptual cross-lingual links with zero shared vocabulary remain harder to capture in default zero-ML mode without opting into embeddings.
