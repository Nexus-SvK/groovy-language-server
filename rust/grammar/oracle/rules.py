"""Milestone 5d (ADR-018): what the generated GroovyParser adds to the ATN, read from
grammar/GroovyParser.g4 into data/parser-rules.json: each rule's context class (`baseContext`),
its top-level alternative labels (for the left-recursive `expression`, the primary and the
recursive alternatives apart), whether its context has an `int t` (argument, local or return
value), and the `t` argument each call passes (`$t` = the caller's)."""
import json, re, sys
from pathlib import Path

here = Path(__file__).resolve().parent
text = (here / "../grammar/GroovyParser.g4").read_text()
text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
text = re.sub(r"//[^\n]*", " ", text)
body = text[text.index("@members"):]
# skip the @members block
depth = 0
for i, c in enumerate(body):
    if c == "{": depth += 1
    elif c == "}":
        depth -= 1
        if depth == 0:
            body = body[i + 1:]
            break

def skip_balanced(s, i, open_, close):
    depth = 0
    while i < len(s):
        c = s[i]
        if c == "'":
            i = s.index("'", i + 1) + 1
            continue
        if c == open_: depth += 1
        elif c == close:
            depth -= 1
            if depth == 0: return i + 1
        i += 1
    raise ValueError("unbalanced")

rules = []
i = 0
header = re.compile(r"\s*([a-z][A-Za-z0-9_]*)")
while i < len(body):
    m = header.match(body, i)
    if not m:
        if body[i:].strip() == "": break
        raise ValueError(f"unexpected at {body[i:i+60]!r}")
    name = m.group(1)
    i = m.end()
    # rule header up to ':'
    head_start = i
    base = None
    params = ""
    while True:
        while body[i].isspace(): i += 1
        if body[i] == "[":
            j = skip_balanced(body, i, "[", "]"); params += body[i:j]; i = j
        elif body.startswith("returns", i) or body.startswith("locals", i):
            i = body.index("[", i); j = skip_balanced(body, i, "[", "]"); params += body[i:j]; i = j
        elif body.startswith("options", i):
            i = body.index("{", i); j = skip_balanced(body, i, "{", "}")
            mm = re.search(r"baseContext\s*=\s*(\w+)", body[i:j]); base = mm.group(1) if mm else base; i = j
        elif body[i] == "@":
            i = body.index("{", i); i = skip_balanced(body, i, "{", "}")
        elif body[i] == ":":
            i += 1; break
        else:
            raise ValueError(f"rule {name}: unexpected {body[i:i+40]!r}")
    # alternatives up to ';' at depth 0
    alts, cur, depth = [], [], 0
    while True:
        c = body[i]
        if c == "'":
            j = body.index("'", i + 1) + 1; cur.append(body[i:j]); i = j; continue
        if c == "{":
            j = skip_balanced(body, i, "{", "}"); cur.append(" {} "); i = j; continue
        if c == "[":
            j = skip_balanced(body, i, "[", "]"); cur.append(body[i:j]); i = j; continue
        if c == "(": depth += 1
        elif c == ")": depth -= 1
        elif c == "|" and depth == 0:
            alts.append("".join(cur)); cur = []; i += 1; continue
        elif c == ";" and depth == 0:
            alts.append("".join(cur)); i += 1; break
        cur.append(c); i += 1
    rules.append((name, base, params, alts))

def cap(s): return s[0].upper() + s[1:]
out = {"rules": []}
for name, base, params, alts in rules:
    labels = []
    for a in alts:
        mm = re.search(r"#\s*(\w+)\s*$", a.strip())
        labels.append(cap(mm.group(1)) if mm else None)
    entry = {"name": name, "context": cap(base or name), "t": bool(re.search(r"\bint\s+t\b", params))}
    if any(labels):
        if name == "expression":
            def lr(a):
                a = re.sub(r"<assoc=\w+>", "", a).strip()
                return re.match(r"(\w+\s*=\s*)?expression\b", a) is not None
            entry["primary"] = [l for a, l in zip(alts, labels) if not lr(a)]
            # ANTLR's left-recursion rewrite: binary alternatives (ending in `expression`), then
            # suffix alternatives, each in grammar order
            def binary(a):
                a = re.sub(r"#\s*\w+\s*$", "", a.strip()).strip()
                return re.search(r"(\w+\s*=\s*)?\bexpression\s*$", a) is not None
            rec = [(a, l) for a, l in zip(alts, labels) if lr(a)]
            entry["recursive"] = [l for a, l in rec if binary(a)] + [l for a, l in rec if not binary(a)]
        else:
            entry["labels"] = labels
    # calls passing t: callee[arg, ...]
    calls = {}
    for a in alts:
        for callee, args in re.findall(r"\b([a-z]\w*)\s*\[([^\]]*)\]", a):
            first = args.split(",")[0].strip()
            calls.setdefault(callee, first)
    entry["calls"] = calls
    out["rules"].append(entry)
json.dump(out, open(here / "../data/parser-rules.json", "w"), indent=1)
print(len(out["rules"]), "rules;", sum(1 for r in out["rules"] if r["t"]), "with t")
