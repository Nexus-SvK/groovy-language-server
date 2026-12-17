"""Compares the Java oracle's dump (oracle/out) with the Rust dump (oracle/rust-out).

Counts every leaf fact (a name, a flag, a modifier, a type name...) that matches. Member lists
are compared in order; a list that matches only when sorted is reported as an order difference
(reflection-backed classes, DIFFERENCES.md). Pass -v to print every difference.
"""
import json
import sys
from collections import Counter

oracle_dir, rust_dir = sys.argv[1], sys.argv[2]
verbose = "-v" in sys.argv[3:]


def load(d, name):
    with open(f"{d}/{name}", encoding="utf-8") as f:
        return json.load(f)


def leaves(v, path=""):
    if isinstance(v, dict):
        for k, x in v.items():
            yield from leaves(x, f"{path}.{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from leaves(x, f"{path}[{i}]")
    else:
        yield path, v


def canon(v):
    return json.dumps(v, sort_keys=True)


def compare_classes(file):
    o = {c["requested"]: c for c in load(oracle_dir, file)["classes"]}
    r = {c["requested"]: c for c in load(rust_dir, file)["classes"]}
    total = matched = 0
    exact_classes = order_only_classes = 0
    report = []
    for name, oc in o.items():
        rc = r.get(name)
        if rc is None:
            report.append(f"{name}: missing in Rust dump")
            continue
        diffs = []
        order_only = []
        for key in sorted(set(oc) | set(rc)):
            ov, rv = oc.get(key), rc.get(key)
            if isinstance(ov, list) and isinstance(rv, list) and key in ("fields", "methods", "constructors", "interfaces"):
                if canon(ov) == canon(rv):
                    pass
                elif Counter(map(canon, ov)) == Counter(map(canon, rv)):
                    order_only.append(key)
                else:
                    om, rm = Counter(map(canon, ov)), Counter(map(canon, rv))
                    only_o = list((om - rm).elements())
                    only_r = list((rm - om).elements())
                    diffs.append(f"{key}: {len(only_o)} only in Java, {len(only_r)} only in Rust")
                    if verbose:
                        diffs.extend(f"    java: {x}" for x in only_o[:20])
                        diffs.extend(f"    rust: {x}" for x in only_r[:20])
            elif canon(ov) != canon(rv):
                diffs.append(f"{key}: java={canon(ov)} rust={canon(rv)}")
        # Leaf count: per member, order-insensitive (members matched as wholes).
        for key, ov in oc.items():
            rv = rc.get(key)
            if isinstance(ov, list) and isinstance(rv, list):
                rm = Counter(map(canon, rv))
                for x in ov:
                    n = sum(1 for _ in leaves(x)) or 1
                    total += n
                    if rm[canon(x)] > 0:
                        rm[canon(x)] -= 1
                        matched += n
            else:
                n = sum(1 for _ in leaves(ov)) or 1
                total += n
                if canon(ov) == canon(rv):
                    matched += n
        if not diffs and not order_only:
            exact_classes += 1
        elif not diffs:
            order_only_classes += 1
            report.append(f"{name}: same facts, different order of {', '.join(order_only)}")
        else:
            report.append(f"{name}: " + "; ".join(diffs[:1]) + (" ..." if len(diffs) > 1 and not verbose else ""))
            if verbose:
                report.extend("  " + d for d in diffs[1:])
    print(f"{file}: {len(o)} classes requested, {exact_classes} identical, {order_only_classes} identical up to member order, "
          f"{len(o) - exact_classes - order_only_classes} with differences")
    print(f"facts:   {matched} of {total} match ({total - matched} differ)")
    for line in report:
        print("  " + line)
    return exact_classes + order_only_classes == len(o)


def compare_index(name):
    o = load(oracle_dir, name)["index"]
    r = load(rust_dir, name)["index"]
    oc, rc = o["classes"], r["classes"]
    only_o = sorted(set(oc) - set(rc))
    only_r = sorted(set(rc) - set(oc))
    flag_diff = sorted(k for k in set(oc) & set(rc) if oc[k] != rc[k])
    op, rp = set(o["packages"]), set(r["packages"])
    om, rm = o.get("bootLayerModules", {}), r.get("bootLayerModules", {})
    ok = not (only_o or only_r or flag_diff or op != rp or om != rm)
    print(f"{name}: java {len(oc)} classes / {len(op)} packages, rust {len(rc)} / {len(rp)}; "
          f"only java {len(only_o)}, only rust {len(only_r)}, flags differ {len(flag_diff)}, "
          f"packages only java {len(op - rp)}, only rust {len(rp - op)}, modules {'same' if om == rm else 'DIFFER'}")
    limit = None if verbose else 10
    for k in only_o[:limit]:
        print(f"  only java: {k}")
    for k in only_r[:limit]:
        print(f"  only rust: {k}")
    for k in flag_diff[:limit]:
        print(f"  flags: {k} java={oc[k]} rust={rc[k]}")
    for k in sorted(op - rp)[:limit]:
        print(f"  package only java: {k!r}")
    for k in sorted(rp - op)[:limit]:
        print(f"  package only rust: {k!r}")
    if om != rm:
        for k in sorted(set(om) | set(rm)):
            if om.get(k) != rm.get(k):
                print(f"  module {k}: java={om.get(k)} rust={rm.get(k)}")
    return ok


ok = compare_classes("classes.json")
ok = compare_classes("classes-wide.json") and ok
for n in ("index-none.json", "index-widget.json", "index-widget-fixture.json"):
    ok = compare_index(n) and ok
sys.exit(0 if ok else 1)
