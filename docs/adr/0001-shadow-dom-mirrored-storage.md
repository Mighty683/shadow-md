# ADR-0001: Shadow DOM Model and Mirrored Per-Folder Storage

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

Markdown knowledge bases (Obsidian, SilverBullet, plain git note repos) typically require users to maintain explicit `[[wikilinks]]`, frontmatter metadata, or backlink sections directly inside `.md` files. This creates friction:
- Tooling mutations pollute git diffs and can conflict with user edits.
- Users who write plain Markdown without manual linking lose graph-based discovery and navigation.
- A single monolithic graph file causes git merge conflicts and forces full rewrites on small edits.
- Placing dotfiles inside every content folder clutters note directories and complicates moving folders externally.

## Decision

1. **Strictly Read-Only Source Files:** `shadow-md` never modifies user `.md` files. No links, hashes, or metadata are written into `.md` content.
2. **100% Tool-Owned Shadow Graph:** Shadow links are computed exclusively by `shadow-md`. AI agents and humans consume the CLI for navigation and retrieval without mutating graph links.
3. **Mirrored Root (`.shadow-md/`):** Shadow metadata lives in a mirrored directory tree at the vault root, with one deterministic pretty-printed JSON file per folder (e.g., `.shadow-md/dir/subdir.json`, `.shadow-md/_root.json`).
4. **Outgoing Edge Ownership:** Each folder's shadow file stores only links *originating* from `.md` files in that folder, along with 12-char BLAKE3 `content_hash` values per file and arbitrary-depth `#heading/breadcrumb` section. Updating one edited file touches only its owning folder's shadow file.
5. **Ephemeral Local Cache (`.shadow-md/.cache/`):** File stat caches (`mtime`/`size`), parsed token caches, and optional embedding vectors live in a gitignored `.cache/` directory and are fully rebuildable.
6. **Runtime Graph Merge & Staleness Detection:** At query/visualization time, `shadow-md` merges structural hierarchy (folders + headings), explicit user links parsed from `.md` (never duplicated in `.shadow-md/`), and shadow links. Incoming shadow links whose target was removed or whose source hash drifted are transparently flagged as `stale`.

## Consequences

- **Positive:** Zero risk of corrupting user notes; small, git-friendly per-folder diffs; fast scoped incremental updates (`~11ms` per file on a 120-file vault); clean separation of committed links vs. disposable local caches.
- **Negative:** Moving or deleting a target file/heading outside `shadow-md` leaves incoming cross-folder shadow links marked `stale` until the next broader `update` or reconciliation pass.
