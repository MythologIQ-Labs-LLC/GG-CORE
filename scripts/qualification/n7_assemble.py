"""Assemble #184 harness invocations. Bookkeeping only: it applies no threshold, drops no
observation and decides nothing about warm-up rows or the host-load definition.

Usage:
  python -I n7_assemble.py combine OUT.jsonl RUN [RUN ...]
  python -I n7_assemble.py cells CELLS.json [--exclude ROLE,ROLE] A=RUN B=RUN B=RUN A=RUN ...

RUN is an output directory of n7_packaged_stop_tail.ps1 or its results.jsonl. Every input must
be clean JSONL: UTF-8 without a byte-order mark, LF line ends, one object with a ``kind`` per
line and no terminal escape character. Anything else is refused (exit 2).

combine  Concatenates invocations that used distinct -RepOffset ranges, so that
         n7_stop_stage_report.py / n7_d2_screen.py --results can count repetitions. A repeated
         (tag, kind, rep) or (tag, requestId) is refused. Identical identity rows are kept
         once; differing ones for a label are refused. Prints the observation count per cell
         and how many of them carry a first-cancel marker (cancelIndexInvocation or
         cancelIndexDaemon equal to 0). The marked rows stay in the file and in the count.
cells    Builds the CELLS.json of stop_cpu_equivalence.py from runs given in execution order
         as A,B,B,A groups. One block per group, cell and invocation repetition; an
         incomplete block is emitted as it is, never dropped. ``hostLoadPct`` is derived from
         the recorded raw sample only for the roles named with --exclude (``daemon`` means the
         measured daemon of that row); without --exclude it is null, which the comparison
         reports as REVIEW.
"""
import json
import pathlib
import sys

# -I excludes the script directory; resolve only our checked-out sibling modules.
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import host_load_sampler as load
import n7_stop_stage_report as gate

MEASURED = gate.STOPS + ("throughput", "recover", "streamCancel")
OBSERVED = ("prefillCancel", "decodeCancel", "streamCancel")
MARKERS = ("cancelIndexInvocation", "cancelIndexDaemon")
BOM = b"\xef\xbb\xbf"


def _has_escape(value):
    if isinstance(value, str):
        return "\x1b" in value
    if isinstance(value, dict):
        return any(_has_escape(k) or _has_escape(v) for k, v in value.items())
    return isinstance(value, list) and any(_has_escape(v) for v in value)


def read_clean_jsonl(path):
    """Rows of one results.jsonl, or BadInput when the file is not clean JSONL."""
    path = pathlib.Path(path)
    path = path / "results.jsonl" if path.is_dir() else path
    try:
        data = path.read_bytes()
    except OSError as exc:
        raise gate.BadInput(f"unreadable results: {path} ({exc})") from exc
    if data.startswith(BOM) or b"\r" in data or b"\x1b" in data or not data.endswith(b"\n"):
        raise gate.BadInput(f"{path.name}: byte-order mark, CR, escape byte or missing final LF")
    try:
        lines = data.decode("utf-8").split("\n")[:-1]
        rows = [gate.strict_json(line) for line in lines]
    except ValueError as exc:
        raise gate.BadInput(f"{path.name}: not UTF-8 JSONL ({exc})") from exc
    for row in rows:
        if not isinstance(row, dict) or "kind" not in row or _has_escape(row):
            raise gate.BadInput(f"{path.name}: row without kind or with an escape character")
    return rows


def _merge_identity(row, identities):
    label = row.get("label")
    known = identities.get(label)
    if known is not None and known != row:
        raise gate.BadInput(f"identity receipts differ for label {label}")
    identities[label] = row
    return known is None


def _claim(seen, key, what):
    if key in seen:
        raise gate.BadInput(f"repeated {what} {key}: use distinct -RepOffset")
    seen.add(key)


def combine(runs):
    """All rows of ``runs`` (lists of rows) in order, refusing ambiguous repetitions."""
    out, identities, seen = [], {}, set()
    for rows in runs:
        gate.validate(rows)
        for row in rows:
            if row["kind"] == "identity" and not _merge_identity(row, identities):
                continue
            if row["kind"] in MEASURED:
                _claim(seen, ("rep", row["tag"], row["kind"], row["rep"]), "tag/kind/rep")
            if row["kind"] in MEASURED and "requestId" in row:
                _claim(seen, ("request", row["tag"], row["requestId"]), "tag/requestId")
            out.append(row)
    return out


def count_cells(rows):
    """Observation count, repetition indices and first-cancel markers per (tag, kind)."""
    cells = {}
    for row in rows:
        if row["kind"] not in MEASURED:
            continue
        cell = cells.setdefault(f"{row['tag']}/{row['kind']}", {"observations": 0, "reps": []})
        cell["observations"] += 1
        cell["reps"].append(row["rep"])
        for marker in MARKERS:
            if row.get(marker) == 0 and type(row[marker]) is int:
                name = "first" + marker[len("cancelIndex"):] + "Cancel"
                cell[name] = cell.get(name, 0) + 1
    for cell in cells.values():
        cell["reps"].sort()
    return cells


def host_load_pct(row, exclude):
    """(percentage or None, reasons) for one row under the caller's exclusion roles."""
    if exclude is None:
        return None, ["no host-load definition supplied (--exclude)"]
    sample = row.get("hostLoadSample")
    if (not isinstance(sample, dict) or sample.get("valid") is not True
            or sample.get("sampler") != "system-times-v1"):
        return None, ["no valid system-times-v1 raw host-load sample"]
    roles = [f"daemon:{row['tag']}" if role == "daemon" else role for role in exclude]
    required = [role for role in roles if role.startswith("daemon:")]
    result = load.external_load(sample.get("begin"), sample.get("end"), roles, required)
    return result["pct"], result["reasons"]


def _entry(label, row, exclude):
    pct, reasons = host_load_pct(row, exclude)
    entry = {"label": label, "observer": row.get("stopCpuObserver"), "hostLoadPct": pct,
             "hostLoadReasons": reasons, "tag": row["tag"], "rep": row["rep"],
             "invocationId": row.get("invocationId"), "stopSentUnixMs": row.get("stopSentUnixMs")}
    entry.update({m: row[m] for m in MARKERS if m in row})
    return entry


def _local_rep(row):
    value = row.get("invocationRep")
    if type(value) is not int or value < 0:
        raise gate.BadInput("row without invocationRep: rerun with the current harness")
    return value


def build_cells(runs, exclude):
    """CELLS.json content from ``runs``: ordered (label, rows) pairs in A,B,B,A groups."""
    cells = {}
    for index, (label, rows) in enumerate(runs):
        gate.validate(rows)
        taken = set()
        for row in rows:
            if row["kind"] not in OBSERVED:
                continue
            name = f"{gate.split_tag(row['tag'])[1]}/{row['kind']}"
            key = (name, index // 4, _local_rep(row))
            if key in taken:
                raise gate.BadInput(f"run {index} has two daemons in cell {name}")
            taken.add(key)
            cells.setdefault(name, {}).setdefault(key[1:], []).append(_entry(label, row, exclude))
    out = {name: [blocks[k] for k in sorted(blocks)] for name, blocks in sorted(cells.items())}
    for name, blocks in out.items():
        for block in blocks:
            sent = [e["stopSentUnixMs"] for e in block if type(e["stopSentUnixMs"]) is int]
            if sent != sorted(sent):
                raise gate.BadInput(f"cell {name}: runs are not in execution order")
    return out


def _write(path, text):
    path = pathlib.Path(path)
    try:
        with path.open("xb") as stream:
            stream.write(text.encode("utf-8"))
    except OSError as exc:
        raise gate.BadInput("refusing unavailable or existing output") from exc


def _labelled(arg):
    label, sep, path = arg.partition("=")
    if label not in ("A", "B") or not sep or not path:
        raise gate.BadInput(f"expected A=RUN or B=RUN, got {arg}")
    return label, read_clean_jsonl(path)


def main(argv):
    try:
        if len(argv) >= 3 and argv[0] == "combine":
            rows = combine([read_clean_jsonl(p) for p in argv[2:]])
            _write(argv[1], "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows))
            print(json.dumps(count_cells(rows), indent=1, sort_keys=True))
            return 0
        if len(argv) >= 3 and argv[0] == "cells":
            rest = argv[2:]
            exclude = None
            if rest[0] == "--exclude":
                exclude, rest = [r for r in rest[1].split(",") if r], rest[2:]
            cells = build_cells([_labelled(a) for a in rest], exclude)
            _write(argv[1], json.dumps(cells, indent=1) + "\n")
            print(json.dumps({name: len(blocks) for name, blocks in cells.items()}, indent=1))
            return 0
        print(__doc__)
        return 2
    except (gate.BadInput, IndexError) as exc:
        print("REVIEW", exc)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
