#!/usr/bin/env python3
"""A/B differential parity: legacy C++ driver vs Rust CLI over seeded case files.

    compare.py <legacy_driver> <rust_cli> <case.json>...  [--json report.json]

Each driver prints JSON lines; results are compared field by field. The
documented rules (the "epsilon"):

- durations: IEEE-754 bit patterns, exact (max abs error reported, must be 0);
- next_seed: the two sides shuffle with different RNGs by design, so each
  shuffle pass (cycle) is compared as a multiset of seed ids;
- a random chain re-seed (chain mode, nothing new in the mix): each side's
  pick must be a member of that mix;
- strings: Qt keeps lone UTF-16 surrogates that a Rust String can't hold;
  they are canonicalised to U+FFFD on the legacy side;
- link ids: where the legacy regex accepted non-ASCII characters (PCRE2
  Unicode case folding: U+017F, U+212A), Rust must return "" (the bug fix).
"""
import json
import re
import struct
import subprocess
import sys
from collections import defaultdict

SURROGATE = re.compile("[\ud800-\udfff]")


def canon(value):
    if isinstance(value, str):
        return SURROGATE.sub("�", value)
    if isinstance(value, list):
        return [canon(v) for v in value]
    if isinstance(value, dict):
        return {k: canon(v) for k, v in value.items()}
    return value


def run(cmd):
    out = subprocess.run(cmd, capture_output=True, check=True).stdout.decode("utf-8", "surrogatepass")
    return [json.loads(line) for line in out.split("\n") if line.strip()]


def as_double(hexbits):
    return struct.unpack("<d", struct.pack("<Q", int(hexbits, 16)))[0]


class Diff(Exception):
    pass


def compare_tracks(a, b, where, stats):
    if len(a) != len(b):
        raise Diff("%s: %d tracks vs %d" % (where, len(a), len(b)))
    for n, (x, y) in enumerate(zip(a, b)):
        da, db = as_double(x["dur"]), as_double(y["dur"])
        err = abs(da - db) if da == da and db == db else (0.0 if x["dur"] == y["dur"] else float("inf"))
        stats["max_abs_error"] = max(stats["max_abs_error"], err)
        if x != y:
            raise Diff("%s track %d: %s vs %s" % (where, n, json.dumps(x, ensure_ascii=False), json.dumps(y, ensure_ascii=False)))


def compare_queue(legacy, rust, seeds, stats):
    cycles = defaultdict(lambda: ([], []))
    # After a random re-seed each side keeps its own pick until a mix adds a track.
    tainted, previous = False, (None, None)
    for x, y in zip(legacy, rust):
        where = "queue op %d (%s)" % (x["i"], x["op"])
        if x["op"] == "next_seed":
            cycles[x["cycle"]][0].append(x["id"])
            cycles[y["cycle"]][1].append(y["id"])
            x, y = dict(x, id=None), dict(y, id=None)
        elif x.get("chain_random") or y.get("chain_random"):
            if not (x.get("chain_random") and y.get("chain_random")):
                raise Diff("%s: chain_random differs" % where)
            for side in (x, y):
                if side["chain_seed"] not in side["mix_ids"]:
                    raise Diff("%s: random chain seed %s not in its mix" % (where, side["chain_seed"]))
            previous, tainted = (x["chain_seed"], y["chain_seed"]), True
            x, y = dict(x, chain_seed=None), dict(y, chain_seed=None)
            stats["random_reseeds"] += 1
        elif "chain_seed" in x:
            if tainted and (x["chain_seed"], y["chain_seed"]) == previous:
                x, y = dict(x, chain_seed=None), dict(y, chain_seed=None)
            else:
                tainted = False
        x, y = dict(x, seen=sorted(x["seen"])), dict(y, seen=sorted(y["seen"]))
        if x != y:
            keys = [k for k in x if x.get(k) != y.get(k)]
            raise Diff("%s: %s differ: %s vs %s" % (where, keys, [x.get(k) for k in keys], [y.get(k) for k in keys]))
    for cycle, (a, b) in cycles.items():
        # A whole pass leads with every seed once; the last may stop partway,
        # where two shuffles legitimately differ: then only no repeats, all seeds.
        for side in (a, b):
            whole = len(side) == len(seeds)
            if (whole and sorted(side) != sorted(seeds)) or len(set(side)) != len(side) or not set(side) <= set(seeds):
                raise Diff("seed pass %d: %s is not a pass over %s" % (cycle, sorted(side), sorted(seeds)))
        if len(a) != len(b):
            raise Diff("seed pass %d: %d seeds vs %d" % (cycle, len(a), len(b)))
        stats["seed_passes"] += 1


def compare_case(legacy, rust, seeds, stats):
    legacy, rust = canon(legacy), canon(rust)
    if len(legacy) != len(rust):
        raise Diff("%d lines vs %d" % (len(legacy), len(rust)))
    queue = [(x, y) for x, y in zip(legacy, rust) if x["sec"] == "queue"]
    for x, y in zip(legacy, rust):
        if (x["sec"], x["i"]) != (y["sec"], y["i"]):
            raise Diff("line order: %s/%s vs %s/%s" % (x["sec"], x["i"], y["sec"], y["i"]))
        where = "%s %d" % (x["sec"], x["i"])
        stats["checks"] += 1
        if x["sec"] == "parse" and "tracks" in x:
            compare_tracks(x["tracks"], y["tracks"], where + " " + x["kind"], stats)
        elif x["sec"] == "link" and any(ord(c) > 127 for c in x["id"]):
            if y["id"] != "" or x["is_link"] != y["is_link"]:
                raise Diff("%s: expected the ASCII-only fix, got %r" % (where, y["id"]))
            stats["link_fixes"] += 1
        elif x["sec"] != "queue" and x != y:
            raise Diff("%s: %s vs %s" % (where, json.dumps(x, ensure_ascii=False)[:400], json.dumps(y, ensure_ascii=False)[:400]))
    compare_queue([q[0] for q in queue], [q[1] for q in queue], seeds, stats)


def main():
    args = sys.argv[1:]
    report = None
    if "--json" in args:
        report = args[args.index("--json") + 1]
        args = args[: args.index("--json")]
    legacy_bin, rust_bin, cases = args[0], args[1], args[2:]
    stats = defaultdict(float)
    failures = []
    for case in cases:
        try:
            with open(case) as fh:
                seeds = [s["id"] for s in json.load(fh)["queue"]["seeds"]]
            compare_case(run([legacy_bin, "parity", case]), run([rust_bin.split()[0], "parity", case] + rust_bin.split()[1:]), seeds, stats)
        except Diff as diff:
            failures.append({"case": case, "diff": str(diff)})
    result = {"seeds_tested": len(cases), "seeds_passed": len(cases) - len(failures),
              "max_abs_error": stats["max_abs_error"], "checks": int(stats["checks"]),
              "seed_passes_compared": int(stats["seed_passes"]), "random_reseeds": int(stats["random_reseeds"]),
              "link_fixes": int(stats["link_fixes"]), "failures": failures}
    print(json.dumps({k: v for k, v in result.items() if k != "failures"}))
    for f in failures[:15]:
        print("FAIL %s: %s" % (f["case"], f["diff"][:600]))
    if report:
        with open(report, "w") as fh:
            json.dump(result, fh, indent=1, ensure_ascii=False)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
