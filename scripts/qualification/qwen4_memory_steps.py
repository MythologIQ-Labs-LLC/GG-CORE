"""Read a completed #289 endurance receipt. No timing claims or verdict changes."""
import argparse
import json
from pathlib import Path


def series(report):
    rows = report["cycles"]
    count = report["planned_cycles"]
    requests = report["requests_per_cycle"]
    if (report["stage"] != "complete" or report["verdict"] not in ("PASS", "REVIEW")
            or type(count) is not int or count < 4 or len(rows) != count
            or type(requests) is not int or requests < 1):
        raise ValueError("need a complete endurance receipt")
    loaded, unloaded = [], []
    for index, row in enumerate(rows, 1):
        if (type(row["cycle"]) is not int or row["cycle"] != index
                or type(row["requests_completed"]) is not int or row["requests_completed"] != requests):
            raise ValueError("missing or out-of-order cycle")
        for phase, values in (("loaded", loaded), ("unloaded", unloaded)):
            value = row[phase]["private_mib"]
            if type(value) is not int or value <= 0:
                raise ValueError("invalid private memory sample")
            values.append(value)
    return loaded, unloaded


def analyze(report, overlap):
    loaded, unloaded = series(report)
    if overlap is not None and any(i < 1 or i > len(loaded) for i in overlap):
        raise ValueError("invalid cleanup cycle")
    changes = []
    for i in range(1, len(loaded)):
        later = i + 1 < len(loaded)
        affected = set(range(i, min(i + 2, len(loaded)) + 1))
        changes.append(dict(
            cycle=i + 1,
            cleanup_overlap=None if overlap is None else bool(affected.intersection(overlap)),
            unloaded_delta_mib=unloaded[i] - unloaded[i-1],
            next_loaded_delta_mib=loaded[i+1] - loaded[i] if later else None,
            next_reload_increment_mib=loaded[i+1] - unloaded[i] if later else None,
            prior_reload_increment_mib=loaded[i] - unloaded[i-1],
            remaining_unloaded_range_mib=[min(unloaded[i:]), max(unloaded[i:])],
            subsequent_cycles=len(loaded) - i - 1))
    return dict(source_verdict=report["verdict"], cycles=len(loaded),
                loaded_range_mib=[min(loaded), max(loaded)],
                unloaded_range_mib=[min(unloaded), max(unloaded)],
                changes=sorted(changes, key=lambda x: -abs(x["unloaded_delta_mib"])))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--cleanup-cycles", nargs="+", type=int,
                        help="One-based cycles with cleanup activity. Omit if unknown.")
    args = parser.parse_args()
    try:
        data = json.loads(args.receipt.read_text(encoding="utf-8-sig"))
        print(json.dumps(analyze(data, args.cleanup_cycles), indent=2))
    except (ValueError, KeyError, TypeError, OSError) as exc:
        parser.error(str(exc))
