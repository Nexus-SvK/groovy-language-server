#!/usr/bin/env python3
"""Copies every distinct document text from the recorded LSP sessions into the parser corpus as
rust/syntax/corpus/s_<session>_<n>.groovy. Hand-written corpus files (no s_ prefix) are kept."""
import glob, hashlib, json, os
here = os.path.dirname(os.path.abspath(__file__))
corpus = os.path.join(here, "..", "corpus")
sessions = os.path.join(here, "..", "..", "app-cases", "lsp", "sessions")
for old in glob.glob(os.path.join(corpus, "s_*")):
    os.remove(old)
seen = set()
for path in sorted(glob.glob(os.path.join(sessions, "*.client.jsonl"))):
    name = os.path.basename(path)[: -len(".client.jsonl")].replace("GroovyServices", "").replace("Tests.test", "_")
    n = 0
    for line in open(path, encoding="utf-8"):
        m = json.loads(line)
        p = m.get("params", {})
        texts = []
        if m["method"] == "textDocument/didOpen":
            texts.append(p["textDocument"]["text"])
        elif m["method"] == "textDocument/didChange":
            texts += [c["text"] for c in p["contentChanges"] if "range" not in c]
        for t in texts:
            h = hashlib.sha1(t.encode()).hexdigest()
            if h in seen:
                continue
            seen.add(h)
            with open(os.path.join(corpus, f"s_{name}_{n}.groovy"), "w", encoding="utf-8", newline="") as f:
                f.write(t)
            n += 1
print(f"{len(seen)} distinct texts from sessions")
