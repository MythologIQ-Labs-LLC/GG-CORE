#!/usr/bin/env python3
"""Fail if any two rendered Deployments have overlapping Pod selectors (#164).

Reads one `helm template` output (stdlib only). For every pair of
Deployments, if one's `spec.selector.matchLabels` is a subset of the other's
Pod template labels, the two controllers would select each other's Pods
(Kubernetes: overlapping selectors make controllers fight). Prints a stable
summary line; exit 1 on overlap or on a Deployment without matchLabels.
"""
import sys


def block(lines, start, indent):
    """`key: value` pairs of the mapping whose items sit at `indent` spaces."""
    out = {}
    for line in lines[start:]:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        lead = len(line) - len(line.lstrip(" "))
        if lead < indent:
            break
        if lead == indent and ": " in stripped:
            key, value = stripped.split(": ", 1)
            out[key] = value.strip().strip('"')
    return out


def find(lines, path):
    """Line index just after the nested key `path` (list of keys)."""
    depth, i = 0, 0
    for key in path:
        target = " " * depth + key + ":"
        while i < len(lines) and lines[i].rstrip() != target:
            i += 1
        if i == len(lines):
            return None
        i, depth = i + 1, depth + 2
    return i, depth


def deployments(text):
    for doc in text.split("\n---"):
        lines = doc.splitlines()
        if "kind: Deployment" not in (l.strip() for l in lines):
            continue
        name = next((l.split(": ", 1)[1] for l in lines if l.startswith("  name: ")), "?")
        sel = find(lines, ["spec", "selector", "matchLabels"])
        tpl = find(lines, ["spec", "template", "metadata", "labels"])
        selector = block(lines, *sel) if sel else {}
        labels = block(lines, *tpl) if tpl else {}
        yield name, selector, labels


def overlaps(found):
    bad = []
    for name, selector, _ in found:
        if not selector:
            bad.append(f"{name}: no matchLabels")
        for other, _, labels in found:
            if other != name and selector.items() <= labels.items():
                bad.append(f"{name} selects pods of {other}")
    return bad


def main(path):
    with open(path, encoding="utf-8") as handle:
        found = list(deployments(handle.read()))
    bad = overlaps(found)
    print(f"deployments={len(found)} overlaps={len(bad)}")
    for line in bad:
        print("OVERLAP " + line, file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
