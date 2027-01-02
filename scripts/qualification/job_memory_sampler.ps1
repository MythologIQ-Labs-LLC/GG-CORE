# GG-CORE #137 DEV-RUN sampler: one JSON line per interval for a running daemon.
# Reads the daemon's Windows Job Object (limit, peak job memory) from outside by
# duplicating the job handle the daemon holds (same technique as
# explicit_memory_limit_job_object.ps1), plus process private bytes and working set.
# Read-only: it never changes the job or the process. Stops when the process exits.
param([Parameter(Mandatory)][int]$ProcessId, [int]$IntervalMs = 250)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class GgJobSample {
  [StructLayout(LayoutKind.Sequential)] struct HANDLE_ENTRY { public IntPtr Object; public IntPtr Pid; public IntPtr Handle; public uint Access; public ushort Backtrace; public ushort TypeIndex; public uint Attrs; public uint Reserved; }
  [StructLayout(LayoutKind.Sequential)] struct BASIC { public long PerProcessUserTimeLimit, PerJobUserTimeLimit; public uint LimitFlags; public UIntPtr MinWs, MaxWs; public uint ActiveProcessLimit; public UIntPtr Affinity; public uint PriorityClass, SchedulingClass; }
  [StructLayout(LayoutKind.Sequential)] struct IOC { public ulong a, b, c, d, e, f; }
  [StructLayout(LayoutKind.Sequential)] struct EXT { public BASIC Basic; public IOC Io; public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed; }
  [DllImport("ntdll.dll")] static extern int NtQuerySystemInformation(int c, IntPtr b, int l, out int r);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint a, bool i, int pid);
  [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
  [DllImport("kernel32.dll")] static extern bool DuplicateHandle(IntPtr sp, IntPtr sh, IntPtr tp, out IntPtr th, uint a, bool i, uint o);
  [DllImport("kernel32.dll")] static extern bool QueryInformationJobObject(IntPtr j, int c, out EXT info, int l, out int r);
  [DllImport("kernel32.dll")] static extern bool IsProcessInJob(IntPtr p, IntPtr j, out bool r);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  // A duplicated JOB_OBJECT_QUERY handle to the job containing pid, or IntPtr.Zero.
  public static IntPtr Open(int pid) {
    int len = 1 << 24; IntPtr buf = Marshal.AllocHGlobal(len); int ret;
    try {
      int st;
      while ((st = NtQuerySystemInformation(64, buf, len, out ret)) == unchecked((int)0xC0000004)) { Marshal.FreeHGlobal(buf); len *= 2; buf = Marshal.AllocHGlobal(len); }
      if (st != 0) return IntPtr.Zero;
      IntPtr proc = OpenProcess(0x0040 | 0x1000, false, pid);
      if (proc == IntPtr.Zero) return IntPtr.Zero;
      long count = Marshal.ReadIntPtr(buf).ToInt64(); int size = Marshal.SizeOf(typeof(HANDLE_ENTRY));
      IntPtr first = IntPtr.Add(buf, IntPtr.Size * 2);
      for (long i = 0; i < count; i++) {
        var e = (HANDLE_ENTRY)Marshal.PtrToStructure(new IntPtr(first.ToInt64() + i * size), typeof(HANDLE_ENTRY));
        if (e.Pid.ToInt64() != pid) continue;
        IntPtr dup; EXT info; int r2; bool inJob;
        if (!DuplicateHandle(proc, e.Handle, GetCurrentProcess(), out dup, 0x0004, false, 0)) continue;
        if (QueryInformationJobObject(dup, 9, out info, Marshal.SizeOf(typeof(EXT)), out r2) && IsProcessInJob(proc, dup, out inJob) && inJob) { CloseHandle(proc); return dup; }
        CloseHandle(dup);
      }
      CloseHandle(proc); return IntPtr.Zero;
    } finally { Marshal.FreeHGlobal(buf); }
  }
  public static string Read(IntPtr job) {
    EXT info; int r;
    if (!QueryInformationJobObject(job, 9, out info, Marshal.SizeOf(typeof(EXT)), out r)) return "|";
    return info.JobMemoryLimit.ToUInt64() + "|" + info.PeakJobMemoryUsed.ToUInt64();
  }
}
'@
$job = [GgJobSample]::Open($ProcessId)
$proc = Get-Process -Id $ProcessId
$epoch = [DateTime]::new(1970, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)
$processStarted = [long]($proc.StartTime.ToUniversalTime() - $epoch).TotalMilliseconds
$tick = 0
while (-not $proc.HasExited) {
    $proc.Refresh()
    # The daemon creates its job after preload; keep looking until it exists.
    if ($job -eq [IntPtr]::Zero -and ($tick++ % 8) -eq 0) { $job = [GgJobSample]::Open($ProcessId) }
    $limit, $peak = if ($job -ne [IntPtr]::Zero) { ([GgJobSample]::Read($job)).Split('|') } else { '', '' }
    try {
    $row = [ordered]@{
        t_ms = [long]([DateTime]::UtcNow - $epoch).TotalMilliseconds
        pid = $proc.Id
        process_started_ms = $processStarted
        handle_count = $proc.HandleCount
        private_bytes = $proc.PrivateMemorySize64
        working_set_bytes = $proc.WorkingSet64
        job_found = ($job -ne [IntPtr]::Zero)
        job_limit_bytes = $limit
        job_peak_bytes = $peak
    }
    } catch {
        if ($proc.HasExited) { break }
        throw
    }
    [Console]::Out.WriteLine(($row | ConvertTo-Json -Compress))
    [Console]::Out.Flush()
    Start-Sleep -Milliseconds $IntervalMs
}
