# Model-free. Exercises the #184 receipt helpers of n7_packaged_stop_tail.ps1: clean JSONL,
# OpenMP environment record, daemon policy line, warm-up marker, repetition identity and the
# external-load sampler round trip. No daemon, model, timing run or measurement.
$ErrorActionPreference = 'Stop'
foreach ($name in 'n7_packaged_stop_tail.ps1', 'n7_ipc.ps1', 'n7_contention.ps1', 'n7_stop_observer.ps1') {
    $errors = $null; $tokens = $null
    $null = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $name), [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw "$name does not parse: $($errors.Message -join '; ')" }
}
. (Join-Path $PSScriptRoot 'n7_receipt.ps1')
. (Join-Path $PSScriptRoot 'n7_host_load.ps1')
$work = Join-Path ([IO.Path]::GetTempPath()) ('n7receipt-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    # Clean JSONL: UTF-8 without BOM, LF, non-ASCII intact, escape sequences removed.
    $esc = [string][char]27
    $accent = [string][char]0xE9
    $row = @{ kind = 'fixture'; text = "caf$accent"; colour = "${esc}[31mred${esc}[0m"; literal = 'a\u001b[1m'; nested = @{ a = @{ b = @{ c = @(@{ d = 1 }) } } } }
    $line = ConvertTo-JsonLine $row
    if ($line.stripped -ne 2) { throw "Expected 2 stripped sequences, got $($line.stripped)" }
    $file = Join-Path $work 'results.jsonl'
    Add-JsonLine $file $line.json
    Add-JsonLine $file (ConvertTo-JsonLine @{ kind = 'second' }).json
    $bytes = [IO.File]::ReadAllBytes($file)
    if ($bytes[0] -eq 0xEF -or $bytes -contains 13 -or $bytes -contains 27 -or $bytes[-1] -ne 10) { throw 'Not clean UTF-8 JSONL bytes' }
    $text = (New-Object Text.UTF8Encoding $false, $true).GetString($bytes)
    $lines = $text.Split("`n")
    if ($lines.Count -ne 3 -or $lines[2] -ne '') { throw 'Expected exactly two LF-terminated lines' }
    $back = $lines[0] | ConvertFrom-Json
    if ($back.text -cne "caf$accent" -or $back.colour -cne 'red' -or $back.literal -cne 'a\u001b[1m' -or $back.nested.a.b.c[0].d -ne 1) {
        throw 'Row did not survive the round trip'
    }
    try { Add-JsonLine $file "a`nb"; throw 'Line break accepted' } catch { if ($_.Exception.Message -ne 'JSON line contains a line break') { throw } }

    # OpenMP environment: absent, plain value, value outside the charset (hashed, never raw).
    $saved = @{}
    foreach ($k in 'OMP_WAIT_POLICY', 'OMP_NUM_THREADS', 'KMP_N7_FIXTURE') { $saved[$k] = [Environment]::GetEnvironmentVariable($k) }
    try {
        $env:OMP_WAIT_POLICY = 'PASSIVE'; Remove-Item Env:OMP_NUM_THREADS -ErrorAction SilentlyContinue
        $env:KMP_N7_FIXTURE = 'se;cret|value'
        $omp = @(Get-OmpEnvironment)
        $json = (ConvertTo-JsonLine @{ kind = 'daemon'; ompEnvironment = $omp }).json
        $wait = $omp | Where-Object { $_.name -eq 'OMP_WAIT_POLICY' }
        $threads = $omp | Where-Object { $_.name -eq 'OMP_NUM_THREADS' }
        $odd = $omp | Where-Object { $_.name -eq 'KMP_N7_FIXTURE' }
        if ($wait.state -ne 'set' -or $wait.value -cne 'PASSIVE') { throw 'OMP_WAIT_POLICY not recorded' }
        if ($threads.state -ne 'absent' -or $threads.ContainsKey('value')) { throw 'Absent variable misrecorded' }
        if ($odd.state -ne 'set' -or $odd.ContainsKey('value') -or $odd.valueSha256 -cnotmatch '^[0-9a-f]{64}$') { throw 'Unsafe value not hashed' }
        if ($json.Contains('se;cret')) { throw 'Unsafe value reached the receipt' }
        if (@($omp | Where-Object { $_.name -eq 'OMP_PROC_BIND' }).Count -ne 1) { throw 'Fixed name missing' }
    } finally {
        foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
    }

    # Daemon policy line: closed pattern only.
    $err = Join-Path $work 'tag.err'
    Set-Content -LiteralPath $err -Value "noise`nOpenMP wait policy: passive (origin=inherited)`nIPC server listening"
    $policy = Get-OmpPolicyLine $err
    if ($policy.policy -ne 'passive' -or $policy.origin -ne 'inherited') { throw 'Policy line not parsed' }
    Set-Content -LiteralPath $err -Value 'OpenMP wait policy: PASSIVE=1 (origin=shell)'
    if ($null -ne (Get-OmpPolicyLine $err)) { throw 'Open-ended policy line accepted' }
    if ($null -ne (Get-OmpPolicyLine (Join-Path $work 'missing.err'))) { throw 'Missing log produced a policy' }

    # Warm-up marker: only rows that sent a cancel are numbered, per invocation and per daemon.
    $script:cancelsSent = 0; $script:cancelsByDaemon = @{}
    $m0 = Get-CancelMarker @{ kind = 'prefillCancel' } 'a-ctx8192-t1'
    $none = Get-CancelMarker @{ kind = 'prefillDeadline' } 'a-ctx8192-t1'
    $unsent = Get-CancelMarker @{ kind = 'streamCancel'; started = $false } 'a-ctx8192-t1'
    $m1 = Get-CancelMarker @{ kind = 'streamCancel'; started = $true } 'a-ctx8192-t1'
    $m2 = Get-CancelMarker @{ kind = 'queuedCancel' } 'b-ctx8192-t1'
    if ($m0.cancelIndexInvocation -ne 0 -or $m0.cancelIndexDaemon -ne 0) { throw 'First cancel not marked' }
    if ($none.Count -ne 0 -or $unsent.Count -ne 0) { throw 'Row without a cancel was marked' }
    if ($m1.cancelIndexInvocation -ne 1 -or $m1.cancelIndexDaemon -ne 1) { throw 'Second cancel misnumbered' }
    if ($m2.cancelIndexInvocation -ne 2 -or $m2.cancelIndexDaemon -ne 0) { throw 'Per-daemon index wrong' }

    # Repetition identity.
    $script:invocationId = 'fixture'
    $context = Get-RowContext 'a-ctx8192-t1' 31 1
    if ($context.rep -ne 31 -or $context.invocationRep -ne 1 -or $context.invocationId -ne 'fixture') { throw 'Row context wrong' }

    # The harness's own Observe wrapper, taken from its source, around stand-in rows.
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'n7_packaged_stop_tail.ps1'), [ref]$null, [ref]$null)
    $observe = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Observe' }, $true))
    if ($observe.Count -ne 1) { throw 'Expected one definition of Observe' }
    . ([scriptblock]::Create($observe[0].Extent.Text))
    $script:cancelsSent = 0; $script:cancelsByDaemon = @{}
    $CollectHostLoad = $false; $tag = 'a-ctx8192-t1'; $rep = 30; $r = 0
    $first = Observe { @{ kind = 'prefillCancel'; ackMs = 1 } }
    $plain = Observe { @{ kind = 'throughput'; ms = 5 } }
    $next = Observe { @{ kind = 'decodeCancel' } }
    if ($first.tag -ne $tag -or $first.rep -ne 30 -or $first.invocationRep -ne 0 -or $first.ackMs -ne 1 -or
        $first.cancelIndexInvocation -ne 0 -or $first.ContainsKey('hostLoadSample')) { throw 'Observed row wrong' }
    if ($plain.ContainsKey('cancelIndexInvocation') -or $plain.rep -ne 30) { throw 'Non-cancel row marked' }
    if ($next.cancelIndexInvocation -ne 1 -or $next.cancelIndexDaemon -ne 1) { throw 'Second observed cancel misnumbered' }
    $CollectHostLoad = $true
    $unsampled = Observe { @{ kind = 'decodeCancel' } }
    if ($unsampled.hostLoadSample.valid -ne $false) { throw 'Requested sample without a sampler not recorded invalid' }

    # Sampling not requested: nothing is added. Requested without a sampler: recorded invalid.
    if ((Get-HostLoadSample $false $null $null).Count -ne 0) { throw 'Unrequested sample recorded' }
    if ($null -ne (Read-HostLoadSnapshot)) { throw 'Snapshot without a sampler' }
    if ((Get-HostLoadSample $true $null $null).hostLoadSample.valid) { throw 'Missing snapshots reported valid' }

    # Sampler round trip (needs python.exe; reads counters only).
    if (Get-Command python.exe -ErrorAction SilentlyContinue) {
        Start-HostLoadSampler
        try {
            $samplerId = $script:loadSampler.Id
            $begin = Read-HostLoadSnapshot
            $spin = [Diagnostics.Stopwatch]::StartNew(); while ($spin.ElapsedMilliseconds -lt 120) { }
            $end = Read-HostLoadSnapshot
            $sample = (Get-HostLoadSample $true $begin $end).hostLoadSample
            $roles = @($end.processes | ForEach-Object { $_.role })
            if (-not $sample.valid -or $roles -notcontains 'harness' -or $roles -notcontains 'sampler') { throw 'Sampler roles missing' }
            $me = $end.processes | Where-Object { $_.role -eq 'harness' }
            if ($me.pid -ne $PID -or -not $me.alive -or $me.cpuTicks -le 0) { throw 'Harness counter missing' }
            if ($end.qpc -le $begin.qpc -or $end.system.kernelTicks -lt $begin.system.kernelTicks) { throw 'Counters did not advance' }
            $copy = (ConvertTo-JsonLine @{ kind = 'fixture'; hostLoadSample = $sample }).json | ConvertFrom-Json
            if ($copy.hostLoadSample.end.processes[0].role -isnot [string]) { throw 'Sample truncated by serialization depth' }
            if ($null -ne (Send-HostLoadCommand 'add harness 0').added) { throw 'Unopenable process registered' }
        } finally { Stop-HostLoadSampler }
        if ($null -ne $script:loadSampler -or $null -ne (Read-HostLoadSnapshot)) { throw 'Sampler not stopped' }
        if (Get-Process -Id $samplerId -ErrorAction SilentlyContinue) { throw 'Sampler process left running' }
        'PASS model-free #184 receipt helpers (with sampler round trip)'
    } else {
        'PASS model-free #184 receipt helpers (sampler round trip NOT RUN: python.exe not found)'
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
