# `shadow-md`

A fast, lightweight CLI for navigating and connecting plain Markdown (`.md`) notes—built for both **humans** and **AI agents**, without a GUI and without ever editing your notes.

## Inspiration

`shadow-md` is inspired by **[Ripwire](https://github.com/redhat-et/ripwire)**. Just as Ripwire maps codebases on the fly so humans and AI agents can find the right context instantly without burning tokens on blind searches, `shadow-md` brings that same model to folders of Markdown notes.

## Core Ideas

- **Your notes stay untouched:** `shadow-md` never edits your `.md` files. All discovered links live separately in a mirrored `.shadow-md/` folder—like a "Shadow DOM" for your notes.
- **Automatic connections, zero manual upkeep:** The tool discovers relationships across folders, files, and `#headings` automatically—no need to maintain `[[wikilinks]]` by hand, while still respecting any links you already wrote.
- **Fast, partial updates:** Edit a single note or folder and update only that part of the graph in milliseconds.
- **Find answers without an LLM:** Ask a question directly from the terminal to pinpoint the exact file and `#heading` where the answer lives.
- **Built for agents, visual for humans:** AI agents can query compact, structured maps and JSON outputs; humans can generate an interactive graph view on demand to explore how folders, files, and sections connect.

## CLI Surface

| Command | Description |
| :--- | :--- |
| `shadow-md init` | Initialize `.shadow-md/` for a notes folder and build the initial graph. |
| `shadow-md update [path]` | Incrementally update the graph for a single edited file, a folder, or the entire vault. |
| `shadow-md locate "<query>"` | Pinpoint the exact `file.md#heading` and `(Lstart-Lend)` locations where an answer lives (`--top-k`, `--json`). |
| `shadow-md context "<query>"` | Pack matching `#heading` Markdown slices + 1-hop related pointers within a character budget (`--budget`, `--top-k`, `--json`). |
| `shadow-md map [scope]` | Output a compact, ranked overview of the vault or a subfolder within a size budget (`--budget`). |
| `shadow-md neighbors <node>` | Show incoming and outgoing connections for a file or `#heading` (`--depth`, `--json`). |
| `shadow-md path <from> <to>` | Find the weighted shortest path connecting two notes or `#headings` (resolves paths, stems, titles, or aliases). |
| `shadow-md doctor` | Inspect vault health without editing notes: broken explicit links (with suggestions), stale shadows, orphan files, and unlinked bridges. |
| `shadow-md viz` | Export the graph as an interactive HTML viewer (`--format html`), Mermaid (`mermaid`), or Graphviz (`dot`). |
| `shadow-md subproject create <paths...>` | Turn folder(s) (or `--all` top-level folders) into isolated sub-projects with their own `.shadow-md/`. |
| `shadow-md subproject remove <paths...>` | Remove sub-project status and merge folder(s) back into the parent project. |
| `shadow-md subproject list` | List discovered sub-projects and cross-project linking rules. |

### Sub-Projects & Isolation

- Any child directory with its own `.shadow-md/` is automatically discovered as a **sub-project** when running commands from a parent directory.
- By default, automatic shadow links are **isolated per sub-project** (no cross-links between sub-projects or parent root files), while parent-level `locate`, `map`, `neighbors`, and `viz` aggregate all sub-projects.
- To enable cross-project shadow links in the parent's `.shadow-md/config.toml`:
  - `cross_project_links = true` — allow all projects to cross-link with each other.
  - `cross_project_groups = [["Praca", "Shared"], [".", "Shared"]]` — allow only specific project groups to cross-link (use `"."` for parent root files).

**Global flags:**
- `--vault <path>` — target notes directory (defaults to current directory)
- `--embeddings` — opt-in flag for local semantic embeddings

## Quick Start

```bash
cargo build --release

./target/release/shadow-md --vault /path/to/notes init
./target/release/shadow-md --vault /path/to/notes locate "your question"
./target/release/shadow-md --vault /path/to/notes map --budget 3000
./target/release/shadow-md --vault /path/to/notes viz --format html --out graph.html
```

For full architecture details, see [docs/DESIGN.md](docs/DESIGN.md).
