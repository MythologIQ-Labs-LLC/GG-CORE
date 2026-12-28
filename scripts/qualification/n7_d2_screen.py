"""Diagnostic D2 timing screen. Use the same arguments as n7_stop_stage_report.
Exit 0 means only that measured upper bounds fit and R1-R8 passed.
Independent review of admission release, phase, trace clocks and hardware remains mandatory.
"""
import math
from pathlib import Path
import sys

# -I excludes the script directory; resolve only our checked-out sibling module.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import n7_stop_stage_report as gate

LIMITS = {"prefillCancel": (1000, 1500), "prefillDeadline": (1000, 1500),
          "decodeCancel": (300, 500), "streamCancel": (300, 500)}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def ms(row, field):
    value = row.get(field)
    check(type(value) in (float, int) and math.isfinite(value) and value >= 0, field)
    return value


def rolling_quiet(row, intervals):
    check(row.get("requestedIntervalMs") == 10 and isinstance(intervals, list)
          and 2 <= len(intervals) <= 3000 and type(row.get("samples")) is int
          and row["samples"] == len(intervals), "rolling samples")
    start = row.get("sampleStartUs")
    check(type(start) is int and start >= ms(row, "cpuObservationStartMs") * 1000,
          "sample order")
    ends, cpu = [0], [0]
    for sample in intervals:
        check(isinstance(sample, dict), "sample")
        us, ticks = sample.get("us"), sample.get("cpuTicks")
        check(type(us) is int and us > 0 and type(ticks) is int and ticks >= 0,
              "invalid interval")
        ends.append(ends[-1] + us)
        cpu.append(cpu[-1] + ticks)
    # Independently reconstruct the two adjacent windows using prefix sums.
    right = len(intervals)
    for _ in range(2):
        left = right - 1
        while left >= 0 and ends[right] - ends[left] < 100001:
            left -= 1
        check(left >= 0 and cpu[right] - cpu[left] < 150000, "unconfirmed window")
        right = left
    end = ms(row, "confirmedQuietMs")
    check(end == (start + ends[-1] + 1000) // 1000, "confirmation timestamp")
    return end, [sample["us"] / 1000 for sample in intervals]


def quiet(row):
    check(row.get("quiesced") is True, "unconfirmed")
    intervals = row.get("cpuIntervals")
    if "sampler" in row:
        check(row["sampler"] == "rolling-v2", "unknown sampler")
        return rolling_quiet(row, intervals)
    check(isinstance(intervals, list) and 2 <= len(intervals) <= 300
          and type(row.get("samples")) is int and len(intervals) == row["samples"], "samples")
    start = ms(row, "sampleStartMs")
    check(start >= ms(row, "cpuObservationStartMs"), "sample order")
    calm = 0
    durations = []
    for sample in intervals:
        check(isinstance(sample, dict) and calm < 2, "extra interval")
        duration = ms(sample, "intervalMs")
        check(duration >= 100, "short legacy interval")
        durations.append(duration)
        calm = calm + 1 if ms(sample, "cpuMs") < 15 else 0
    end = ms(row, "confirmedQuietMs")
    check(calm == 2 and -0.000001 <= end - start - math.fsum(durations) < 1.000001,
          "confirmation timestamp")
    return end, durations


def observe(row):
    kind = row["kind"]
    check(row.get("postTerminalRead") == "TIMEOUT", "late or missing probe")
    if kind != "prefillDeadline":
        check(row.get("ack") is True, "negative ACK")
        last = max(ms(row, "ackMs"), ms(row, "terminalMs"))
        if kind == "queuedCancel":
            return None, []
        check(last <= ms(row, "cpuObservationStartMs"), "ACK or terminal after observation")
    end, intervals = quiet(row)
    if kind == "prefillDeadline":
        timeout = ms(row, "timeoutMs")
        elapsed = ms(row, "answeredAfterMs")
        bound = ms(row, "deadlineToQuietUpperMs")
        check(elapsed >= timeout > 0 and bound >= elapsed - timeout + end,
              "deadline origin")
        end = bound
    return end, intervals


def within(values, limits):
    # Nearest rank, separately for each scenario, context, label and worker count.
    check(len(values) >= 30, "fewer than 30 observations")
    p95 = sorted(values)[math.ceil(len(values) * 95 / 100) - 1]
    return p95, max(values), p95 <= limits[0] and max(values) <= limits[1]


def screen(rows, args):
    check({"8192", "16384"} <= set(args.contexts), "both contexts required")
    modes = {r.get("sampler", "legacy") for r in rows if r["kind"] in LIMITS}
    check(len(modes) == 1, "missing or mixed timing methods")
    cells = {(f"{label}-ctx{ctx}-t{t}", kind): {} for label in args.labels
             for ctx in args.contexts for t in args.threads for kind in (*LIMITS, "queuedCancel")}
    for row in rows:
        if row["kind"] not in (*LIMITS, "queuedCancel"):
            continue
        key = row["tag"], row["kind"]
        check(key in cells and row["rep"] not in cells[key], "extra or duplicate row")
        cells[key][row["rep"]] = row
    ok = True
    for (tag, kind), records in cells.items():
        values, intervals, invalid = [], [], []
        for rep, row in records.items():
            try:
                value, samples = observe(row)
                values.append(value)
                intervals.extend(samples)
            except ValueError as exc:
                invalid.append((rep, str(exc)))
        if intervals and modes == {"rolling-v2"}:
            ticks = [sample["cpuTicks"] for row in records.values()
                     for sample in row["cpuIntervals"]] if not invalid else []
            if ticks:
                step = min((v for v in ticks if v > 0), default=None)
                print(tag, kind, "sample ms min/max", min(intervals), max(intervals),
                      "zero fraction", ticks.count(0) / len(ticks),
                      "min positive CPU ticks", step, "observed max ms", max(values))
        if invalid or len(values) < 30 or set(records) != set(range(args.reps)):
            print(tag, kind, "REVIEW valid", len(values), "invalid", invalid)
            ok = False
        elif kind == "queuedCancel":
            print(tag, kind, len(values), "see R2/R4 and independent backend review")
        else:
            p95, peak, fits = within(values, LIMITS[kind])
            print(tag, kind, len(values), "upper p95/max ms", p95, peak,
                  "interval range ms", min(intervals), max(intervals), "within limits", fits)
            ok = ok and fits
    return ok


def main(argv):
    args = gate.args_of(argv)
    args.require_stream = True
    try:
        gate.check_args(args)
        out = Path(args.out)
        rows = gate.load_jsonl(Path(args.results) if args.results else out / "results.jsonl", "results")
        gate.validate(rows)
        if args.installed_manifest:
            gate.verify_installed(rows, args)
        joined = gate.join(rows, gate.load_traces(out, args.trace, rows), args.trace_label)
        baseline = gate.rules(rows, joined, args)
        timing = screen(rows, args)
        phase = all(trace_ok(r) for r in joined if r["stages"] is not None)
        print("R1-R8", baseline, "timing", timing, "traced unary phase", phase)
        print("Diagnostic only. Independent release and final work evidence required.")
        return 0 if baseline and timing and phase else 1
    except (gate.BadInput, ValueError, KeyError, TypeError, OverflowError, OSError) as exc:
        print("REVIEW", exc)
        return 2


def trace_ok(row):
    stage = row["stages"]
    kind = row["kind"]
    if stage["incomplete"] or kind == "queuedCancel":
        return not stage["incomplete"]
    expected = "decode" if kind == "decodeCancel" else "prefill"
    # A late release invalidates a quiet observation. Wall clock alignment
    # still needs independent review even when the timestamps are ordered.
    origin = row.get("tailClockOriginUnixMs")
    release = stage.get("s4_unix_ms")
    return (type(origin) is int and origin > 0 and release is not None
            and release <= origin + ms(row, "confirmedQuietMs")
            and stage.get("phase") == expected
            and (kind != "prefillDeadline" or stage.get("anchor") == "daemon_deadline"))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
