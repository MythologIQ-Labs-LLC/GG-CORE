"""#336 aligned campaign analysis: parity, observer effect, repeats, schedule contrast,
per-expert kernel classes and token-level convergence. Read-only over the evidence."""
import collections, json, re, sys
from pathlib import Path
P = Path(r"C:\dev\mythologiq\gg-core-336\research\336")
sys.path.insert(0, str(P))
import capcmp, compare, routing
from capture_summary import per_node

M1 = Path(r"D:\ggcore-qual-evidence\r336-qwen4-drift-096a8c39\matrix-1")
out = {}


def same(a, b):
    return Path(a).read_bytes() == Path(b).read_bytes()


def controls():
    out["parity_vs_matrix1"] = {"cpu-one": same("parity/cpu-one.txt", M1 / "0-cpu-one.txt"),
                                "cpu-split": same("parity/cpu-split.txt", M1 / "1-cpu-split.txt")}
    out["observer"] = {f"A-{c}": same(f"A-capture/{c}.txt", f"parity/cpu-{c[:-2]}.txt")
                       for c in ("one-a", "one-b", "aligned-a", "aligned-b")}
    out["observer"].update({f"B-{c}": same(f"B-capture/{c}.txt", f"B-off/cpu-{c[:-2]}.txt")
                            for c in ("one-a", "one-b", "aligned-a", "aligned-b")})
    for f in ("parity", "A-capture", "B-off", "B-capture"):
        r = json.loads(Path(f, "runs.json").read_text())
        out.setdefault("inputs_unchanged", {})[f] = r["unchanged"] and all(x["exit"] == 0 for x in r["runs"])


def repeats(phase):
    for s in ("one", "aligned"):
        rep = capcmp.compare(f"{phase}-{s}-a", f"{phase}-{s}-b")
        out.setdefault("repeat_unequal", {})[f"{phase}-{s}"] = sum(not r["equal"] for r in rep)


def contrast(phase):
    rep = capcmp.compare(f"{phase}-one-a", f"{phase}-aligned-a")
    Path(f"{phase}-one_vs_aligned.json").write_text(json.dumps(rep, indent=0))
    nodes = [(n, t, pos, w) for n, t, pos, w in per_node(rep)]
    out[f"{phase}_contrast"] = dict(slices=len(rep), unequal=sum(not r["equal"] for r in rep),
        qkvz0=[p for n, _, pos, _ in nodes if n == "linear_attn_qkvz-0" for p in pos],
        first_unequal_nodes=[dict(node=n, positions=pos, max_abs=w) for n, _, pos, w in nodes if pos][:12])
    return rep


def experts(phase, tiled):
    """Per layer: (position, slot) pairs with identical FFN input; unequal by kernel pair."""
    ka, kb = routing.kernels(f"{phase}-one-a", tiled), routing.kernels(f"{phase}-aligned-a", tiled)
    ia, ca = routing.routes(f"{phase}-one-a"); ib, cb = routing.routes(f"{phase}-aligned-a")
    ga, la = capcmp.index(f"{phase}-one-a"); gb, lb = capcmp.index(f"{phase}-aligned-a")
    table = collections.Counter(); first = None
    for layer in sorted(ka):
        fa = capcmp.node(f"{phase}-one-a", ga[f"hc_mixed-{layer}#1"], la)
        fb = capcmp.node(f"{phase}-aligned-a", gb[f"hc_mixed-{layer}#1"], lb)
        ok = [p for p in range(37) if fa[p][2] == fb[p][2] and ia[layer][p] == ib[layer][p]]
        for op in ("ffn_moe_gate", "ffn_moe_up", "ffn_moe_down"):
            xa = capcmp.node(f"{phase}-one-a", ga[f"{op}-{layer}"], la)
            xb = capcmp.node(f"{phase}-aligned-a", gb[f"{op}-{layer}"], lb)
            for p in ok:
                ra, rb = xa[p][2], xb[p][2]; w = len(ra) // 8
                for s in range(8):
                    pair = (ka[layer][p][s], kb[layer][p][s]); eq = ra[s*w:(s+1)*w] == rb[s*w:(s+1)*w]
                    table[(op, pair, eq)] += 1
                    if not eq and first is None:
                        e = ia[layer][p][s]
                        first = dict(layer=layer, op=op, position=p, slot=s, expert=e, kernels=pair,
                                     rows_one=ca[layer][0][e], rows_aligned=cb[layer][int(p >= 12) + int(p >= 24)][e])
    out[f"{phase}_experts_identical_input"] = {f"{op} {a}/{b} {'equal' if eq else 'UNEQUAL'}": n
                                               for (op, (a, b), eq), n in sorted(table.items())}
    out[f"{phase}_first_unequal_expert_slot"] = first
    out[f"{phase}_threshold_crossings"] = {l: sorted({(e, ca[l][0][e], cb[l][c][e]) for c in cb[l] for e in cb[l][c]
        if (ca[l][0][e] >= 8) != (cb[l][c][e] >= 8)}) for l in sorted(ca) if l < 3}


def tokens(phase_dir):
    runs = {c: compare.parse(Path(phase_dir, f"cpu-{c}.txt").read_text(), f"cpu-{c}") for c in ("one", "aligned")}
    c = compare.contrast(runs["one"], runs["aligned"])
    s0 = {k: v["steps"][0]["adjusted_top5"][:2] for k, v in runs.items()}
    out[f"tokens_{phase_dir}"] = dict(step0=s0, first_score=c["first_score"], first_token=c["first_token"],
                                      lengths={k: len(v["steps"]) for k, v in runs.items()})


if __name__ == "__main__":
    controls()
    for ph, tiled in (("A", True), ("B", False)):
        repeats(ph); contrast(ph); experts(ph, tiled)
    tokens("parity"); tokens("B-off")
    Path("analysis.json").write_text(json.dumps(out, indent=1, default=str))
    print(json.dumps(out, indent=1, default=str))
