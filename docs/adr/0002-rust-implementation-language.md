# ADR-0002: Rust as Implementation Language

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

`shadow-md` targets vaults of hundreds to a few thousand Markdown files and needs to satisfy two primary constraints simultaneously:
- **Fast in production:** Ripwire-class single-binary CLI with ~5ms startup, sub-second full vault scans, and millisecond incremental updates.
- **Easy to iterate:** Frequent experimentation with Markdown parsing, graph algorithms, ranking weights, schema evolution, and optional local ML embeddings (`--embeddings`).

We evaluated Rust, C++23, Go, C, TypeScript (Bun), and Python.

## Decision

Implement `shadow-md` in **Rust (Edition 2024)** with a lean default dependency set (`clap`, `pulldown-cmark`, `blake3`, `serde`, `serde_json`, `toml`, `walkdir`) and gate optional local ONNX embeddings (`fastembed`) behind a Cargo feature flag (`--features embeddings`, off by default).

## Rationale

- **Production speed:** Matches C/C++23 startup latency and throughput (`~0.57s` full scan and `~11ms` incremental single-file update on a 120-file vault in `--release`).
- **Iteration speed:** Once dependencies are cached, incremental `cargo test` rebuilds complete in `<1s`, and `serde` / `clap` / `pulldown-cmark` make schema and algorithm changes far faster than maintaining C/C++ headers and CMake build glue.
- **Optional local embeddings:** `fastembed` provides tokenization and ONNX inference cleanly behind a single feature flag without requiring CGo (Go), separate C++ tokenizer bindings, or a Python runtime.
- **Default builds stay tiny:** Keeping embeddings behind `--features embeddings` preserves fast compiles and zero ML downloads for the default deterministic CLI.

## Consequences

- **Positive:** Single-binary distribution, memory safety, strong UTF-8 handling for multilingual notes, fast incremental tests, and clean feature-gated extensibility.
- **Negative:** Initial clean builds (especially with `--features embeddings`) take longer than Go or minimal C (`~11s` default clean build, `~49s` with ONNX embeddings enabled).
