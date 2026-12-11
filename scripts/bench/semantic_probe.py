#!/usr/bin/env python3
"""Diagnosis for explore-eval: would static code embeddings (Model2Vec potion-code-16M) find the
definitions a behavior question asks about, alone or fused with BM25F (reciprocal rank fusion)?

Reads the indexes `cargo xtask bench` built (<work>/<repo>/rust/.codegraphV/codegraph.db) and the
BM25F rankings question_probe.rs wrote (QUESTION_PROBE_OUT, one JSON object per line). Prints, per
method, how many targets rank within the first 8. Per-question detail only for the tuning set:
the held-out set prints totals, so nothing is tuned on it.

    semantic_probe.py <work dir> <questions.json> <bm25.jsonl> [--totals-only]
"""
import json
import os
import re
import sqlite3
import sys

import numpy as np

# SEM_MODEL picks the embedder: Model2Vec's static potion-code-16M (default), or the transformer
# it was distilled from, nomic-ai/CodeRankEmbed (pinned revision), as the ceiling.
SEM_MODEL = os.environ.get("SEM_MODEL", "potion-code-16M")
CODERANK_REVISION = "3c4b60807d71f79b43f3c4363786d9493691f8b1"
QUERY_PREFIX = "Represent this query for searching relevant code: "


def load_model():
    if SEM_MODEL == "CodeRankEmbed":
        from sentence_transformers import SentenceTransformer
        model = SentenceTransformer("nomic-ai/CodeRankEmbed", trust_remote_code=True, revision=CODERANK_REVISION)
        model.max_seq_length = 256
        return lambda texts, query=False: model.encode([QUERY_PREFIX + t if query else t for t in texts], batch_size=64)
    from model2vec import StaticModel
    encode = load_model()
    print(f"embedder: {SEM_MODEL}")
    return lambda texts, query=False: model.encode(texts)

SKIP_KINDS = {"file", "import", "export", "parameter", "variable", "module", "namespace", "field", "property", "enum_member"}
TOP = 8
RRF_K = 60


def split_identifier(text):
    parts = []
    for word in re.split(r"[^0-9A-Za-z_]+", text):
        for piece in filter(None, word.split("_")):
            parts += [p.lower() for p in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z0-9]+|[A-Z]+", piece)]
    return parts


def non_production(path):
    p = "/" + path
    return any(s in p for s in ("/tests/", "/test/", "/benches/", "/examples/")) or re.search(r"(_test|_tests|\.test|\.spec)\.\w+$", path)


def definitions(root):
    db = sqlite3.connect(f"file:{os.path.join(root, '.codegraphV', 'codegraph.db')}?mode=ro", uri=True)
    rows = db.execute("SELECT name, kind, file_path, start_line, end_line, docstring, signature FROM nodes").fetchall()
    files = {}
    seen = set()
    out = []
    for name, kind, path, start, end, doc, sig in rows:
        if kind in SKIP_KINDS or non_production(path) or (path, name) in seen:
            continue
        seen.add((path, name))
        if path not in files:
            try:
                with open(os.path.join(root, path), encoding="utf-8", errors="replace") as f:
                    files[path] = f.read().splitlines()
            except OSError:
                files[path] = []
        lines = files[path][max(start, 1) - 1:min(end, start + 40)]
        head = " ".join(split_identifier(name)) + " " + " ".join(split_identifier(os.path.splitext(path)[0]))
        out.append({
            "name": name, "path": path,
            "short": f"{kind} {head} {doc or ''} {sig or ''}",
            "body": f"{kind} {head} {doc or ''}\n" + "\n".join(lines),
        })
    return out


def ranks(scores, defs):
    order = np.argsort(-scores, kind="stable")
    return {(defs[i]["name"], defs[i]["path"]): r + 1 for r, i in enumerate(order)}


def main():
    work, set_path, bm25_path = sys.argv[1:4]
    totals_only = "--totals-only" in sys.argv
    encode = load_model()
    print(f"embedder: {SEM_MODEL}")
    spec = json.load(open(set_path))
    bm25 = {}
    for line in open(bm25_path):
        row = json.loads(line)
        bm25[row["id"]] = {(r["name"], r["path"]): i + 1 for i, r in enumerate(row["ranked"])}
    hits = {m: 0 for m in ("bm25", "sem-short", "sem-body", "rrf-short", "rrf-body")}
    targets_total = 0
    for repo in spec["repos"]:
        defs = definitions(os.path.join(work, repo["name"], "rust"))
        emb = {k: encode([d[k] for d in defs]) for k in ("short", "body")}
        for k in emb:
            emb[k] = emb[k] / np.maximum(np.linalg.norm(emb[k], axis=1, keepdims=True), 1e-9)
        for q in repo["queries"]:
            qv = encode([q["q"]], query=True)[0]
            qv = qv / max(np.linalg.norm(qv), 1e-9)
            sem = {k: ranks(emb[k] @ qv, defs) for k in emb}
            b = bm25.get(q["id"], {})
            fused = {}
            for k in sem:
                keys = set(sem[k]) | set(b)
                score = {key: 1 / (RRF_K + sem[k].get(key, 10**6)) + 1 / (RRF_K + b.get(key, 10**6)) for key in keys}
                order = sorted(keys, key=lambda key: -score[key])
                fused[k] = {key: i + 1 for i, key in enumerate(order)}
            row = []
            for t in q["targets"]:
                key = tuple(t.split("@", 1))
                targets_total += 1
                got = {"bm25": b.get(key), "sem-short": sem["short"].get(key), "sem-body": sem["body"].get(key), "rrf-short": fused["short"].get(key), "rrf-body": fused["body"].get(key)}
                for m, r in got.items():
                    hits[m] += bool(r and r <= TOP)
                row.append(f"{t} " + " ".join(f"{m}={got[m] or '-'}" for m in got))
            if not totals_only:
                print(q["id"], q["q"])
                for r in row:
                    print("   ", r)
    print(f"targets within the first {TOP} (of {targets_total}): " + ", ".join(f"{m} {n}" for m, n in hits.items()))


if __name__ == "__main__":
    main()
