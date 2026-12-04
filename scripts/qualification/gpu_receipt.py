"""Strict model-free parser for serial libtest --nocapture receipts."""
import re

HEADER = re.compile(r"test (\S+) \.\.\.(?: (.*))?")
MARKER = re.compile(r"GPUQUAL ([a-zA-Z0-9_.]+)=(.*)")
SUMMARY = re.compile(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;(?: finished in [0-9.]+s)?")


def executed_tests_pass(log, returncode, names, markers, owners):
    """Accept exact test identities and required markers from their designated tests."""
    if returncode != 0 or len(names) != len(set(names)):
        return False
    expected = set(names)
    if set(owners) != set(markers) or not set(owners.values()) <= expected:
        return False
    seen, values = set(), {}
    pending, summary = None, False
    for line in log.splitlines():
        line = line.strip()
        match = HEADER.fullmatch(line)
        if match:
            name, line = match.groups()
            line = line or ""
            if summary or pending is not None or name not in expected or name in seen:
                return False
            pending = name
        if line == 'ok':
            if pending is None or summary:
                return False
            seen.add(pending)
            pending = None
            continue
        if line in ('FAILED', 'ignored') or line.startswith('ignored,'):
            return False
        if line.startswith('test result:'):
            match = SUMMARY.fullmatch(line)
            if summary or pending is not None or not match or int(match[1]) != len(expected):
                return False
            summary = True
        match = MARKER.fullmatch(line)
        if match:
            if summary or pending is None:
                return False
            key, value = match.groups()
            values.setdefault(key, []).append((pending, value))
    if not summary or seen != expected:
        return False
    for marker in markers:
        match = MARKER.fullmatch(marker)
        if not match:
            return False
        key, wanted = match.groups()
        observed = values.get(key, [])
        if len(observed) != 1:
            return False
        owner, value = observed[0]
        if owner != owners[marker] or not value.strip():
            return False
        if wanted and value != wanted:
            return False
        if not wanted and key.endswith('.tokens'):
            if not re.fullmatch(r'[1-9][0-9]*', value):
                return False
    return True
