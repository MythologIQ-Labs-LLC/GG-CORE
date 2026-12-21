"""Host conditions recorded beside each Qwen4 performance repetition (#289)."""
import subprocess


def gpu_conditions():
    """Device state before a repetition, to show whether other GPU work was competing."""
    out = subprocess.run(["nvidia-smi", "--query-gpu=utilization.gpu,clocks.sm,temperature.gpu,"
                          "power.draw,pstate,memory.used", "--format=csv,noheader,nounits"],
                         capture_output=True, text=True, timeout=30, check=False)
    fields = ("utilization_pct", "sm_clock_mhz", "temperature_c", "power_w", "pstate", "memory_used_mib")
    rows = out.stdout.strip().splitlines() if out.returncode == 0 else []
    return dict(zip(fields, (v.strip() for v in rows[0].split(",")))) if len(rows) == 1 else None


def host_cpu_busy_pct():
    """Whole-machine CPU use over two seconds with the daemon idle. The experts run on
    the CPU, so other work here (a renderer, a compiler) directly lowers decode speed."""
    command = ("(Get-Counter '\\Processor(_Total)\\% Processor Time' -SampleInterval 1 "
               "-MaxSamples 2).CounterSamples | Select-Object -Last 1 -ExpandProperty CookedValue")
    out = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", command],
                         capture_output=True, text=True, timeout=60, check=False)
    try:
        return round(float(out.stdout.strip()), 1) if out.returncode == 0 else None
    except ValueError:
        return None
