# `shadow-md` — Architecture & Design Specification

## 1. Overview

`shadow-md` is a fast, lightweight, zero-daemon CLI tool for navigating and indexing plain Markdown (`.md`) note repositories. Inspired by how **Ripwire** maps codebases for fast, deterministic, token-efficient context retrieval, `shadow-md` constructs a **non-invasive "Shadow DOM" knowledge graph** over a folder of Markdown files without ever modifying the user's `.md` files.

### Core Principles

1. **Strictly Read-Only Source Files:** User `.md` files are never edited. No injected `[[wikilinks]]`, no added frontmatter, no embedded hashes.
2. **100% Tool-Owned Graph:** Links in the shadow graph are computed exclusively by `shadow-md` (deterministically, or with optional local embeddings). AI agents **consume** the CLI for fast navigation; they do not author or mutate graph links.
3. **Zero-LLM Standalone Value:** Works completely offline and without an agent. A human can ask where an answer lives in their vault (`shadow-md locate`) or render a visual graph (`shadow-md viz`) directly from the terminal.
4. **Fast & Incremental:** Designed for vaults of **hundreds to a few thousand `.md` files**. Supports scoped partial reparsing (`shadow-md update <file|folder>`) so editing one note never requires rebuilding the entire vault.
5. **Honesty & Provenance:** Every edge in the graph preserves its origin (explicit user link, folder/heading structure, or tool-generated shadow link) and surfaces staleness transparently when source files drift.
6. **Good-Enough Linking Over Perfection:** `shadow-md` does not need to construct a flawless or exhaustive knowledge graph. Its goal is to provide fast, *good-enough* linking and navigation signals that give an AI agent sufficient entry points and context to collaborate effectively with the user over their knowledge base.

---

## 2. Three-Layer Graph Model

At query or visualization time, `shadow-md` assembles an in-memory graph by merging three layers:

1. **Source Layer (User's `.md` files — read-only):**
   The raw Markdown files and directory hierarchy.
2. **Extracted Layer (Derived deterministically at build/query time):**
   - **Folder & containment structure:** Directory tree (`folder → file`) and heading hierarchy (`file → h1 → h2 → ...`).
   - **Explicit user links:** Existing `[[wikilinks]]`, standard `[text](relative/path.md#anchor)` links, and `#tags` parsed from `.md`. These are **never duplicated** into `.shadow-md/` files.
3. **Shadow Layer (Persisted in `.shadow-md/`):**
   - Exclusively **tool-generated cross-note / cross-section links** (plus lightweight content hashes for drift detection).

---

## 3. Node Granularity & Addressing

Graph nodes represent both **files** and **any-depth `#heading` anchors**:

- **File node:** `projects/auth/oauth.md`
- **Heading/section node:** `projects/auth/oauth.md#token-flow/refresh-rotation`

Using the full slugged heading breadcrumb (`#h1/h2/h3`) prevents collisions between repeated generic headings (e.g., multiple `## Overview` or `### Notes` sections in the same file).

---

## 4. Storage Layout & Git Hygiene

`shadow-md` uses a **mirrored root** directory (`.shadow-md/`) with **per-folder shadow files** and **outgoing edge ownership**.

```text
my-notes/
├── projects/
│   └── auth/
│       ├── oauth.md               # Untouched user content
│       └── tokens.md
├── notes/
│   └── security.md
└── .shadow-md/                    # Mirrored root (committed to git)
    ├── config.toml                # Linker mode, thresholds, ignore patterns
    ├── projects/
    │   └── auth.yaml              # Outgoing shadow links for files in projects/auth/
    ├── notes.yaml                 # Outgoing shadow links for files in notes/
    └── .cache/                    # Gitignored: stat cache, BM25 stats, local vectors
```

### Key Storage Rules

- **Mirrored Root:** Keeps the user's actual note folders completely clean (no scattered dotfiles) and avoids carrying stale metadata when moving folders externally.
- **Per-Folder Files:** Avoids a single monolithic graph file, keeping git diffs small and minimizing merge conflicts.
- **Outgoing Ownership:** Each folder's shadow file only stores links *originating* from `.md` files inside that folder. Updating a single `.md` file only rewrites its corresponding folder's shadow file—no cascading writes across unrelated folders.
- **Content Hashes (Outside `.md`):**
  - Short content hashes (e.g., 12-char hash) per file and anchored section live inside the mirrored folder shadow file so drift can be detected even on a fresh `git clone`.
  - Fast local `mtime`/`size` stat checks, term statistics (BM25), and optional local embedding vectors live in `.shadow-md/.cache/` (gitignored and fully rebuildable).

### Example Mirrored Shadow File (`.shadow-md/projects/auth.yaml`)

```yaml
version: 1
files:
  oauth.md:
    hash: "a1b2c3d4e5f6"
    sections:
      token-flow/refresh-rotation:
        hash: "9f8e7d6c5b4a"
        links:
          - to: "../../notes/security.md#jwt-expiry"
            score: 0.84
            strategy: lexical # or "hybrid" when local embeddings are enabled
```

---

## 5. Incremental Updates & Drift Handling

When a user edits a note and triggers a scoped update:

```bash
shadow-md update projects/auth/oauth.md
# or
shadow-md update projects/auth/
```

1. **Fast skip:** Check `.cache/` stat (`mtime`/`size`) and `content_hash` to skip unchanged files/sections.
2. **Scoped reparse:** Re-extract headings, explicit links, and section content fingerprints only for the changed file(s).
3. **Recompute outgoing shadow links:** Score changed sections against the vault index and rewrite only the affected mirrored folder file(s) (e.g., `.shadow-md/projects/auth.yaml`).
4. **Lazy incoming staleness detection:** If a heading or file was deleted/renamed, incoming shadow links from other folders are not rewritten during a single-file update; instead, they are flagged as `stale` during graph build (and can be cleaned up via a broader `update` or `prune` pass).

---

## 6. Linker & Semantic Graph Engine (A/B Testable)

`shadow-md` builds a small, high-signal semantic graph by combining **folder structure**, **explicit internal links**, and **content similarity**.

The content linker is designed behind a pluggable strategy interface so approaches can be A/B tested on real vaults:

| Mode | Activation | Mechanism |
| :--- | :--- | :--- |
| **Strategy A — Lexical + Structural** | **Default** | Zero ML. Combines unlinked title/heading mentions, BM25/TF-IDF lexical overlap over section content, and folder-distance weighting (prioritizing cross-folder bridges over siblings already linked by folder structure). |
| **Strategy C — Hybrid (Lexical + Local Embeddings)** | **Opt-in flag** (`--embeddings` or `embeddings = true` in `config.toml`) | Combines Strategy A with a lightweight local embedding model (cached in `.shadow-md/.cache/`) via Reciprocal Rank Fusion (RRF). |

*Note: Whether Strategy C should become the default will be decided after A/B evaluation on real note vaults using `shadow-md compare`.*

### Controlling Graph Density
- Cap outgoing shadow links per section (top-$k$ above a minimum score threshold) to prevent dense "hairball" graphs.
- Explicit user links carry the highest edge weight; structural folder/heading edges carry baseline locality weight; shadow edges carry their normalized confidence score.

---

## 7. Standalone Question Locator (No Agent Required)

To let a user (or an agent) pinpoint where an answer lives without an LLM reading the vault:

```bash
shadow-md locate "how do we handle expired refresh tokens?"
```

1. **Seed scoring:** Match the query against all file and `#heading` nodes using the active strategy (Lexical or Hybrid) to obtain top seed anchors.
2. **Graph diffusion (Personalized PageRank):** Propagate relevance from the seed nodes across explicit links, shadow links, and folder/heading hierarchy. This surfaces central hub notes or connected sections that answer the question even if they don't repeat the exact query phrasing.
3. **Result output:** Return the top ranked `file.md#heading/path` locations, match provenance (direct content hit vs. graph-connected hub), and the short path connecting them—in compact human-readable output or `--json` for agents.

---

## 8. Planned CLI Surface

| Command | Purpose |
| :--- | :--- |
| `shadow-md init` | Initialize `.shadow-md/` config, `.gitignore` entry for `.cache/`, and perform initial vault scan. |
| `shadow-md update [path]` | Incrementally reparse a single file, folder, or full vault and update its mirrored shadow file(s). |
| `shadow-md locate "<query>"` | Find exact `file#heading` locations where an answer lives (no LLM required). Supports `--json`. |
| `shadow-md map [path\|node]` | Ripwire-style token-budgeted (`--budget N`) ranked map of notes, headings, and key links for agents/humans. |
| `shadow-md neighbors <node>` | Inspect incoming and outgoing explicit, structural, and shadow links (`--depth N`). |
| `shadow-md viz [node]` | Render the full graph or a focused subgraph to `--format html\|mermaid\|dot`, color-coded by edge type and folder cluster. |
| `shadow-md compare` | A/B compare Strategy A (lexical) vs. Strategy C (hybrid embeddings) on edge overlap, speed, and `locate` results. |

---

## 9. Technical Stack (Rust)

- **Language & Toolchain:** Rust (Edition 2024, `rustc 1.98+`), compiled to a single fast binary with ~5ms startup.
- **Feature Flags:** Default build ships **Strategy A** (zero ML, tiny binary, fast compiles). **Strategy C** local embeddings are gated behind a Cargo feature flag (`--features embeddings`, backed by `fastembed` / ONNX) so default iteration stays lightweight.
- **Core Crates:**
  - **Markdown parsing:** `pulldown-cmark` (fast CommonMark/GFM event parser for headings, links, and section text)
  - **Hashing:** `blake3` (blazing-fast 12-char `content_hash` per file and heading section)
  - **CLI parsing:** `clap` (derive-based subcommands and flags)
  - **Serialization & Config:** `serde`, `serde_json` (pretty-printed deterministic JSON for mirrored per-folder shadow files and `--json` output), `toml` (`.shadow-md/config.toml`)
  - **Filesystem traversal:** `walkdir`
  - **Optional local embeddings (Strategy C):** `fastembed` behind an abstract `Linker` / `Embedder` trait

---

## 10. Open Decisions (Next Iterations)

- **Exact ranking & threshold tuning:** Edge weights (explicit vs. structural vs. shadow), top-$k$ caps, and RRF parameters to be tuned via `shadow-md compare` on real vaults.
- **Strategy C (`--embeddings`) evaluation:** Implement the `fastembed` backend behind `--features embeddings` and A/B test against Strategy A.
- **File move/rename ergonomics:** Deciding whether `shadow-md update` detects moved files via content-hash matching automatically or via an explicit `shadow-md mv` helper.
