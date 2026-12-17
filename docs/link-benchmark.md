# Link benchmark on the RPG campaign

Run from the root with Python 3 and a release build. The harness writes only
temporary vaults. To reproduce the comparison against the original commit on
a Unix system, use a separate target directory for the baseline.

```sh
baseline=$(mktemp -d)
git archive 0932614 Cargo.toml Cargo.lock src | tar -x -C "$baseline"
cargo build --release --locked --manifest-path "$baseline/Cargo.toml"
cargo build --release --locked
python3 -B scripts/benchmark.py "$baseline/target/release/shadow-md" target/release/shadow-md --runs 7 --rerank
```

Omit the baseline argument to evaluate only the current build. The script
recognizes this fixture's inline Markdown links and wikilinks. It keeps visible
labels, strips destinations and markup, and ignores committed shadows. It
counts distinct resolved file pairs, excluding self-links. The unresolved
wikilink to King Aurelius IV has no exact file stem match. Only 15 of 104
notes provide reference links. Missing references are not proof of errors.

## Release results

Seven runs per binary, alternating order, median elapsed time including CLI
startup. Each init starts without a shadow cache. The warm command updates
the unchanged first labeled note in path order. File scores are the maximum
section score for each directed pair. All runs reproduced the first run's
file scores and every scoped update preserved them.

| Build | Init | Warm update | Directed recovery | Undirected recovery |
| --- | ---: | ---: | ---: | ---: |
| 0932614 | 1681.9 ms | 32.9 ms | 38/58 | 41/55 |
| Indexed | 138.8 ms | 33.6 ms | 38/58 | 41/55 |

Both produced 1,686 directed pairs and 1,117 undirected pairs. No directed
file score changed in this comparison. Timing depends on hardware and load.
The index trades memory and build work for fewer comparisons. Semantic mode
still considers all targets. These runs used the default lexical configuration.

## Offline ranking experiment

For the three experimental rows, rank the same 335 direct or reverse neighbors
of labeled sources. They contain 44 of 58 references. Break ties by path.
P@5 divides reference hits by 75 slots, micro recall by 58 references, and
MRR averages the reciprocal rank of the first hit over 15 sources (zero if
missing). Precision here measures agreement with an incomplete reference.

| Ranking | Hits in top five | P@5 | Micro recall@5 | MRR |
| --- | ---: | ---: | ---: | ---: |
| Current outgoing links | 16 | 21.33% | 27.59% | 0.4746 |
| Maximum directional score | 16 | 21.33% | 27.59% | 0.4660 |
| Filename stem in source, then maximum score | 32 | 42.67% | 55.17% | 0.7433 |
| Logistic regression | 33 | 44.00% | 56.90% | 0.7778 |

Five folds hold out every fifth labeled source in sorted order. Training
excludes pairs touching held-out sources. Graph features come from the full
stripped vault. Features include directional scores, neighborhood overlap,
resource allocation, normalized Adamic-Adar and a filename mention. Unmarked
pairs are weak negatives. Scores are used only for ranking.

One additional hit over a simple filename rule is weak evidence for shipping
a model. Retained labels frequently name the destination. Test on independent
vaults and human-reviewed suggestions before changing default ranking.
