# `shadow-md`

A fast, lightweight, zero-daemon CLI that builds a non-invasive **"Shadow DOM" knowledge graph** over plain Markdown (`.md`) notes—without ever modifying your `.md` files.

## Inspiration

`shadow-md` is directly inspired by **[Ripwire](https://github.com/redhat-et/ripwire)** (*"the ripgrep of AI context"*). Just as Ripwire parses codebases deterministically on the fly, ranks structure with Personalized PageRank, and gives both humans and AI agents compact, honest maps of where things live without background daemons or bloated databases, `shadow-md` brings that same philosophy to Markdown knowledge bases.

## Key Ideas

- **Strictly Read-Only `.md` Files:** Your notes are never edited—no injected `[[wikilinks]]`, frontmatter, or hashes.
- **Mirrored Per-Folder Shadow Storage (`.shadow-md/`):** Tool-generated links and BLAKE3 content hashes live in a mirrored folder tree with outgoing edge ownership, keeping git diffs small and your note folders clean.
- **File & Any-Depth `#heading` Granularity:** Nodes address both files (`notes/auth.md`) and nested heading breadcrumbs (`notes/auth.md#token-flow/refresh-rotation`).
- **Incremental Updates:** Reparse and relink a single edited file or subfolder in milliseconds (`shadow-md update path/to/note.md`).
- **Standalone Answer Locator (No LLM Required):** `shadow-md locate "<question>"` combines lexical scoring with Personalized PageRank over explicit, structural, and shadow edges to pinpoint exact `file.md#heading` sections.
- **Interactive & Text Visualizations:** Export the graph to a self-contained Material Design 3 HTML viewer (with nested folder boundaries, File/Header levels, and folder filtering), Mermaid, or Graphviz DOT.
- **Pluggable Linking Strategies:** Ships with **Strategy A** (zero-ML lexical + structural) by default; **Strategy C** (opt-in local embeddings via `--embeddings`) is designed as a feature-flagged extension for A/B comparison.

## Quick Start

```bash
# Build release binary
cargo build --release

# Initialize .shadow-md/ in a folder of Markdown notes
./target/release/shadow-md --vault /path/to/notes init

# Incrementally update after editing a file or folder
./target/release/shadow-md --vault /path/to/notes update path/to/note.md

# Find exact file#heading locations for a question (human-readable or --json for agents)
./target/release/shadow-md --vault /path/to/notes locate "how do we handle refresh tokens?"

# Print a Ripwire-style compact, PageRank-ordered map within a character budget
./target/release/shadow-md --vault /path/to/notes map --budget 3000

# Inspect incoming and outgoing connections for a node
./target/release/shadow-md --vault /path/to/notes neighbors "path/to/note.md#section"

# Generate an interactive HTML graph (or --format mermaid / dot)
./target/release/shadow-md --vault /path/to/notes viz --format html --out /tmp/shadow-graph.html
```

Or install globally via Cargo:

```bash
cargo install --path .
```

## Architecture

See [docs/DESIGN.md](docs/DESIGN.md) for the full architecture and design specification.
