"""Read-only development smoke check for an idle, loaded Windows daemon.

Run with the same IPC environment as gg-core-cli status --json.
Never prints prompts, model paths, credentials or raw daemon responses.
"""
import json
import subprocess
import sys
import time


def read_status(binary):
    result = subprocess.run([binary, "status", "--json"], capture_output=True,
                            timeout=15, check=True)
    payload = json.loads(result.stdout)
    if not isinstance(payload, dict) or not isinstance(payload.get("resources"), dict):
        raise ValueError("missing status resources")
    return payload


def check(payload):
    models = payload.get("models")
    if not isinstance(models, list) or not any(
            isinstance(m, dict) and m.get("state") == "ready" for m in models):
        raise ValueError("no ready model")
    r = payload["resources"]
    rss, cpu = r.get("memory_rss_bytes"), r.get("cpu_utilization_percent")
    used, limit = r.get("admission_slots_used"), r.get("admission_slots_limit")
    if r.get("process_rss_available") is not True or type(rss) is not int or rss <= 0:
        raise ValueError("daemon working set unavailable")
    if (r.get("process_cpu_available") is not True or type(cpu) not in (int, float)
            or not 0 <= cpu <= 100):
        raise ValueError("daemon CPU unavailable")
    if type(limit) is not int or limit <= 0 or type(used) is not int or used != 0:
        raise ValueError("admission slots missing or still occupied")
    return f"ready, idle slots 0/{limit} occupied, RSS {rss} bytes, CPU {cpu:.2f}%"


def main(binary):
    read_status(binary)
    time.sleep(0.5)
    return check(read_status(binary))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python check_local_status.py PATH_TO_GG_CORE_CLI")
    try:
        print(main(sys.argv[1]))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(str(error) if type(error) is ValueError else "status invocation or JSON failed")
