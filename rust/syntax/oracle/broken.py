#!/usr/bin/env python3
"""Generates realistic broken Groovy files (states an editor sees while typing) from the valid
corpus files into rust/syntax/broken/: a dangling `.` after an identifier, a missing closing
bracket, a file cut off mid-way, an incomplete binary expression, an unclosed string. The parser
oracle (oracle/build.sh broken) then records Groovy's syntax errors for each."""
import glob, os, re, random

here = os.path.dirname(os.path.abspath(__file__))
corpus = os.path.join(here, "..", "corpus")
out = os.path.join(here, "..", "broken")
os.makedirs(out, exist_ok=True)
for f in glob.glob(os.path.join(out, "*.groovy")) + glob.glob(os.path.join(out, "*.oracle.json")):
    os.remove(f)
rng = random.Random(42)
sources = sorted(f for f in glob.glob(os.path.join(corpus, "*.groovy"))
                 if os.path.basename(f).startswith(("h_", "s_")) and "declarations" not in f)
n = 0
def emit(name, text):
    global n
    with open(os.path.join(out, f"b{n:04d}_{name}.groovy"), "w", encoding="utf-8", newline="") as g:
        g.write(text)
    n += 1
for path in sources:
    text = open(path, encoding="utf-8", newline="").read()
    stem = os.path.basename(path)[:-7][:30]
    lines = text.split("\n")
    idents = [m for m in re.finditer(r"\b[a-z][A-Za-z0-9_]*\b(?![(\w])", text)]
    for m in rng.sample(idents, min(3, len(idents))):
        emit(stem + "_dot", text[: m.end()] + "." + text[m.end():])
    closers = [m.start() for m in re.finditer(r"[)\]}]", text)]
    for c in rng.sample(closers, min(3, len(closers))):
        emit(stem + "_noclose", text[:c] + text[c + 1:])
    if len(lines) > 2:
        for k in rng.sample(range(1, len(lines) - 1), min(2, len(lines) - 2)):
            emit(stem + "_cut", "\n".join(lines[:k]) + "\n")
    ops = [m for m in re.finditer(r" [+*-] [^\n]*", text)]
    for m in rng.sample(ops, min(2, len(ops))):
        emit(stem + "_op", text[: m.start() + 3] + text[m.end():])
    quotes = [m.start() for m in re.finditer(r'"[^"\n$]*"', text)]
    for q in rng.sample(quotes, min(1, len(quotes))):
        end = text.index('"', q + 1)
        emit(stem + "_quote", text[:end] + text[end + 1:])
print(f"{n} broken files in {os.path.normpath(out)}")
