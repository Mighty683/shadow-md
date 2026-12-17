"""Offline diagnostic only. Train on other source notes, never the evaluated source."""
from collections import defaultdict
from math import exp, log
from pathlib import Path


def graph_features(scores, sources, texts):
    neighbors = defaultdict(set)
    for a, b in scores:
        neighbors[a].add(b)
        neighbors[b].add(a)
    for a in sources:
        for b in sorted(neighbors[a]):
            common = sorted(neighbors[a] & neighbors[b])
            yield (a, b), (
                1.0,
                scores.get((a, b), 0),
                scores.get((b, a), 0),
                len(common) / len(neighbors[a] | neighbors[b]),
                sum(1 / len(neighbors[c]) for c in common),
                sum(1 / log(len(neighbors[c])) for c in common) / len(neighbors[a]),
                float(Path(b).stem.casefold() in texts[a]),
            )


def dot(weights, features):
    return sum(w * x for w, x in zip(weights, features))


def fit(rows):
    # Class-balanced logistic regression. Missing references are weak negatives.
    positives = sum(label for _, label in rows)
    negatives = len(rows) - positives
    if not positives or not negatives:
        raise ValueError("each training fold needs both classes")
    weights = [0.0] * len(rows[0][0])
    for _ in range(150):
        gradient = [0.01 * w for w in weights]
        gradient[0] = 0.0
        for features, label in rows:
            error = 1 / (1 + exp(-dot(weights, features))) - label
            scale = error / (2 * (positives if label else negatives))
            for i, x in enumerate(features):
                gradient[i] += scale * x
        weights = [w - 2 * g for w, g in zip(weights, gradient)]
    return weights


def held_out(scores, truth, root):
    sources = sorted({a for a, _ in truth})
    texts = {a: (root / a).read_text().casefold() for a in sources}
    features = dict(graph_features(scores, sources, texts))
    yield "Maximum directional score", {k: max(x[1], x[2]) for k, x in features.items()}
    yield "Title first + maximum score", {
        k: x[-1] + max(x[1], x[2]) for k, x in features.items()
    }
    predictions = {}
    for fold in range(5):
        test = set(sources[fold::5])
        # Exclude reverse pairs touching held-out sources as well.
        rows = [(x, pair in truth) for pair, x in features.items()
                if test.isdisjoint(pair)]
        weights = fit(rows)
        for pair, x in features.items():
            if pair[0] in test:
                predictions[pair] = dot(weights, x)
    yield "Held-out logistic regression", predictions
