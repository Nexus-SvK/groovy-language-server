#!/usr/bin/env python3
"""Builds the unit 4 corpus in rust/resolve/corpus/<case>/:
- one case per recorded LSP session: the documents open before its first request (open/ and
  open.txt, in didOpen order), its files on disk (disk/), and for the classpath session a second
  case with the jar on groovy.classpath;
- one single-file case per hand-written parser corpus file (rust/syntax/corpus/h_* and e_*).
Identical cases are kept once. Usage: python3 -I rust/resolve/oracle/corpus.py"""
import glob, hashlib, json, os, shutil

here = os.path.dirname(os.path.abspath(__file__))
rust = os.path.normpath(os.path.join(here, "..", ".."))
corpus = os.path.join(here, "..", "corpus")
sessions = os.path.join(rust, "app-cases", "lsp", "sessions")
shutil.rmtree(corpus, ignore_errors=True)
os.makedirs(corpus)
seen = set()

def rel(uri):
    p = uri.replace("{root}/", "")
    while p.startswith("./"):
        p = p[2:]
    return p.replace("/./", "/")

def write_case(name, opened, disk_dir=None, classpath=None):
    key = hashlib.sha1(json.dumps([opened, disk_dir and sorted(os.listdir(disk_dir)), classpath]).encode()).hexdigest()
    if key in seen:
        return
    seen.add(key)
    d = os.path.join(corpus, name)
    os.makedirs(os.path.join(d, "open"))
    with open(os.path.join(d, "open.txt"), "w") as f:
        for path, text in opened:
            f.write(path + "\n")
            target = os.path.join(d, "open", path)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            with open(target, "w", encoding="utf-8", newline="") as g:
                g.write(text)
    if disk_dir:
        shutil.copytree(disk_dir, os.path.join(d, "disk"))
    if classpath:
        with open(os.path.join(d, "classpath.txt"), "w") as f:
            f.write("\n".join(classpath) + "\n")

for path in sorted(glob.glob(os.path.join(sessions, "*.client.jsonl"))):
    base = os.path.basename(path)[: -len(".client.jsonl")]
    name = base.replace("GroovyServices", "").replace("Tests.test", "_")
    opened = []
    for line in open(path, encoding="utf-8"):
        m = json.loads(line)
        if m["method"] == "textDocument/didOpen":
            td = m["params"]["textDocument"]
            opened.append((rel(td["uri"]), td["text"]))
        elif not m["method"].startswith("textDocument/did") and not m["method"].startswith("workspace/didChange"):
            break
    files = os.path.join(sessions, base + ".files")
    disk = files if os.path.isdir(files) else None
    jar = os.path.join(files, "lib", "widget.jar")
    write_case(name, opened, disk)
    if os.path.exists(jar):
        write_case(name + ".with_jar", opened, disk, ["disk/lib/widget.jar"])

syntax = os.path.join(rust, "syntax", "corpus")
for f in sorted(glob.glob(os.path.join(syntax, "h_*.groovy")) + glob.glob(os.path.join(syntax, "e_*.groovy"))):
    stem = os.path.basename(f)[: -len(".groovy")]
    text = open(f, encoding="utf-8", newline="").read()
    write_case(stem, [("src/main/groovy/" + os.path.basename(f), text)])
print(f"{len(seen)} cases in {os.path.normpath(corpus)}")
