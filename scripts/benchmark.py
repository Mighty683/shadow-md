"""Evaluate the RPG fixture in disposable vaults. Run from the repository root."""
import argparse
from collections import defaultdict
import json
from pathlib import Path
import re
from statistics import median, mean
from subprocess import run
from tempfile import TemporaryDirectory
from time import perf_counter
from urllib.parse import unquote

LINK = re.compile(r"(?<!!)(?:\[\[([^\]]+)\]\]|\[([^\]]*)\]\(([^)]+)\))")
LINK_TITLE = re.compile(r'\s+["\'].*$')


def prepare(vault, root):
    files = sorted(vault.rglob("*.md"))
    file_set = set(files)
    by_name = defaultdict(list)
    for path in files:
        by_name[path.stem].append(path)
    truth, unresolved = set(), set()

    for path in files:
        rel = path.relative_to(vault)

        def strip(match):
            wiki, label, href = match.groups()
            if wiki:
                href, _, alias = wiki.partition("|")
                label = alias or href
            else:
                href = LINK_TITLE.sub("", href.strip()).strip("<>")
            name = unquote(href.split("#")[0])
            target = (path.parent / name).resolve()
            if wiki and len(by_name[Path(name).stem]) == 1:
                target = by_name[Path(name).stem][0]
            if target not in file_set:
                unresolved.add((str(rel), name))
            elif target != path:
                truth.add((str(rel), str(target.relative_to(vault))))
            return label

        dest = root / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(LINK.sub(strip, path.read_text()))
    print(f"{len(files)} notes, {len(truth)} directed references, "
          f"{len(unresolved)} unresolved source/target pairs excluded")
    return truth


def read_edges(root):
    store = root / ".shadow-md"
    scores = {}
    for path in sorted(store.rglob("*.json")):
        folder = path.relative_to(store).with_suffix("")
        if folder.parts[0].startswith("."):
            continue
        if folder == Path("_root"):
            folder = Path()
        for name, file in json.loads(path.read_text())["files"].items():
            for section in file.get("sections", {}).values():
                for link in section.get("links", []):
                    pair = (str(folder / name), link["to"].split("#")[0])
                    scores[pair] = max(scores.get(pair, 0), link["score"])
    return scores


def undirected(edges):
    return {tuple(sorted(pair)) for pair in edges}


def report(scores, truth):
    ranked = defaultdict(list)
    for (a, b), score in sorted(scores.items(), key=lambda item: (-item[1], item[0])):
        ranked[a].append(b)
    sources = sorted({a for a, _ in truth})
    hits = []
    for a in sources:
        hits.append([i for i, b in enumerate(ranked[a], 1) if (a, b) in truth])
    top = sum(i <= 5 for row in hits for i in row)
    mrr = mean(1 / row[0] if row else 0 for row in hits)
    pairs, labels = undirected(scores), undirected(truth)
    print(f"directed {len(scores.keys() & truth)}/{len(truth)} of {len(scores)} predictions, "
          f"undirected {len(pairs & labels)}/{len(labels)} of {len(pairs)} predictions")
    print(f"{len(sources)} sources, P@5 {top/(5*len(sources)):.2%}, "
          f"micro R@5 {top/len(truth):.2%}, MRR {mrr:.4f}")


def measure(binary, root, *args):
    start = perf_counter()
    run([binary, "--vault", root, *args], check=True, capture_output=True)
    return 1000 * (perf_counter() - start)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path, nargs="+")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--vault", type=Path, default=Path("examples/rpg-campaign"))
    parser.add_argument("--rerank", action="store_true", help="evaluate experimental five-fold logistic ranking")
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        base = Path(tmp)
        truth = prepare(args.vault.resolve(), base / "input")
        if not truth or args.runs < 1:
            parser.error("need resolved references and at least one run")
        benchmark(args, base, truth)


def benchmark(args, base, truth):
    from shutil import copytree
    cold, warm = defaultdict(list), defaultdict(list)
    results = {}
    unstable = defaultdict(int)
    for n in range(args.runs):
        order = args.binaries if n % 2 == 0 else reversed(args.binaries)
        for i, binary in enumerate(order):
            root = base / f"{n}-{i}"
            copytree(base / "input", root)
            cold[binary].append(measure(binary.resolve(), root, "init"))
            scores = read_edges(root)
            if results.setdefault(binary, scores) != scores:
                unstable[binary] += 1
            note = root / sorted(a for a, _ in truth)[0]
            warm[binary].append(measure(binary.resolve(), root, "update", note))
            if read_edges(root) != scores:
                raise ValueError(f"scoped update changed predictions for {binary}")
    for binary in args.binaries:
        print(f"{binary}: median init {median(cold[binary]):.1f} ms, "
              f"update {median(warm[binary]):.1f} ms")
        print(f"{unstable[binary]} runs differed from first run")
        report(results[binary], truth)
        baseline = results[args.binaries[0]]
        changed = sum(baseline.get(k) != results[binary].get(k)
                      for k in baseline.keys() | results[binary].keys())
        print(f"{changed} directed pairs changed vs first binary (including scores)")


    if args.rerank:
        from rerank import held_out
        for name, ranking in held_out(results[args.binaries[-1]], truth, base / "input"):
            print(f"{name}, labeled sources only (direct + reverse candidates)")
            report(ranking, truth)


if __name__ == "__main__":
    main()
