"""Check a single completed #335 native comparison log. No model execution."""
import argparse
import re
from pathlib import Path

PROMPTS = (2047, 2048, 2049, 2559, 2560, 2561, 6144)
EVENT = re.compile(
    r"creating\s+(non-SWA|SWA) KV cache, size = (\d+) cells"
    r"|GG335 prompt=(\d+) matched=16 reduced_build=(true|false)\b"
    r"|test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored;"
)


def verify(lines, reduced):
    expected = []
    for prompt in PROMPTS:
        for size in (8192, 2560):
            expected.extend([("non-SWA", 8192), ("SWA", size)])
        expected.append((str(reduced).lower(), prompt))
    expected.append(("ok", 1, 0, 0))
    index = 0
    for line in lines:
        for event in EVENT.finditer(line):
            kind, cells, prompt, mode, status, passed, failed, ignored = event.groups()
            if kind:
                value = (kind, int(cells))
            elif prompt:
                value = (mode, int(prompt))
            else:
                value = (status, int(passed), int(failed), int(ignored))
            if index >= len(expected) or value != expected[index]:
                raise ValueError(f"unexpected allocation, comparison or result at event {index + 1}")
            index += 1
    if index != len(expected):
        raise ValueError(f"incomplete log: {index}/{len(expected)} events")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--build", choices=("full", "reduced"), required=True)
    args = parser.parse_args()
    try:
        with args.log.open(encoding="utf-8-sig") as stream:
            verify(stream, args.build == "reduced")
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print("DEV ONLY: 7 comparisons, 112 matched token IDs, 14 cache pairs confirmed")
