# Runs INSIDE the build VM. GG-CORE #184 packaged stop-tail and throughput comparison of
# exact daemons (C1 fixed-512, C2 time-paced, N7 deterministic successor) over the real
# authenticated named-pipe IPC, real Qwen2.5-0.5B Q4_K_M. For each daemon x context x threads:
# prefill-dominated throughput, cancel_request during prefill, deadline during prefill, and the
# post-stop CPU tail until the daemon process is quiescent; then a recovery request.
# Stop-stage revision (N7_STOP_STAGE_TRACE_PLAN.md): decode-phase and queued cancels, two workers,
# and GG_CORE_STOP_TRACE=1 for -TraceLabels so the daemon's stage events land in <tag>.err.
# IPC client functions are those of ggcore-qual-smoke.ps1. No prompt text is logged.
param(
    [string[]]$Daemons,              # label=path pairs, e.g. 'c2=C:\out\ggn7b1\bin\gg-core-cli.exe'
    [string]$Out = 'C:\out\g184stop',
    [int[]]$Threads = @(1, 2, 0),    # 0 = daemon auto (min(logical,16)/2 workers)
    [int[]]$Contexts = @(8192, 16384),
    [int]$Reps = 3,
    [string[]]$TraceLabels = @(),    # labels launched with GG_CORE_STOP_TRACE=1 (stage events on stderr)
    [string]$ModelPath = 'C:\Preview\models\qwen2.5-0.5b-instruct-q4_k_m.gguf',
    [string]$RuntimeDir = '',       # historical comparisons only; never used for pinned packages
    [string]$ManifestSha256 = '',   # trusted installed package manifest digest
    [switch]$AllowUnpinnedHistorical, # explicitly non-acceptance diagnostic mode
    [switch]$CollectStopCpu300, # optional diagnostic for cancellation only
    [switch]$CollectStopCpuObserver, # optional #184 R3 separately timed observer (cancellation only)
    [string]$HostLoadFile = ''               # optional host-side load log; its last line is recorded per throughput row
)
$ErrorActionPreference = 'Stop'
# PowerShell -File accepts a comma-separated array as a single argument.
$Daemons = @($Daemons | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$TraceLabels = @($TraceLabels | ForEach-Object { $_ -split ',' } | Where-Object { $_ })
$Out = [IO.Path]::GetFullPath($Out)

# Refuse wrong or missing fixture BEFORE creating any measurements or staging.
# Logging a digest without comparing it to the approved model is not provenance.
$expectedModelBytes = 491400032
$expectedModelSha256 = '74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db'
if (Test-Path -LiteralPath $Out) { throw "Refusing existing evidence directory: $Out" }
if (-not (Test-Path -LiteralPath $ModelPath -PathType Leaf)) {
    throw 'Approved GGUF model file missing'
}
$modelFile = Get-Item -LiteralPath $ModelPath
if ($modelFile.Length -ne $expectedModelBytes) {
    throw "Unapproved GGUF model size: expected $expectedModelBytes bytes"
}
$modelHash = (Get-FileHash -LiteralPath $ModelPath -Algorithm SHA256).Hash.ToLowerInvariant()
if ($modelHash -ne $expectedModelSha256) { throw 'Unapproved GGUF model SHA-256' }
if ($Reps -lt 1 -or $Threads.Count -eq 0 -or $Contexts.Count -eq 0) {
    throw 'Qualification matrix cannot be empty or have zero repetitions'
}
if ($Daemons.Count -eq 0) { throw 'No packaged daemons specified' }
if ($AllowUnpinnedHistorical) {
    if ($ManifestSha256) { throw 'Historical mode cannot be combined with an installed manifest pin' }
} else {
    if ($Daemons.Count -ne 1) { throw 'Installed acceptance requires one daemon per invocation' }
    if ($RuntimeDir) { throw 'Installed acceptance forbids external runtime DLLs' }
    if ($ManifestSha256 -cnotmatch '^[0-9a-f]{64}$') { throw 'Trusted installed manifest SHA-256 required' }
    Import-Module (Join-Path $PSScriptRoot '..\packaging\lib\GgCorePackaging.psm1') -Force
}
$installedManifest = $null
$installedRoot = $null
$runtimeInventory = @()
$labels = @{}
foreach ($pair in $Daemons) {
    if ($pair -notmatch '^([a-zA-Z0-9_-]+)=(.+)$') {
        throw 'Invalid daemon label/path pair (expected safe-label=exe-path)'
    }
    if ($labels.ContainsKey($Matches[1])) { throw 'Duplicate daemon label' }
    if (-not (Test-Path -LiteralPath $Matches[2] -PathType Leaf)) {
        throw 'Missing packaged daemon executable'
    }
    $labels[$Matches[1]] = $true
    if (-not $AllowUnpinnedHistorical) {
        $installedExe = Get-Item -LiteralPath $Matches[2] -Force
        if ($installedExe.Name -cne 'gg-core-cli.exe') { throw 'Expected packaged CLI filename' }
        $installedRoot = $installedExe.Directory.FullName
        $installedManifest = Test-GgPackage -Directory $installedRoot -ManifestSha256 $ManifestSha256
        $runtimeInventory = @($installedManifest.files | Where-Object {
            $_.path -cmatch '^[A-Za-z0-9._-]+$' -and
            ($_.path -ceq 'gg-core-cli.exe' -or $_.path -match '\.dll$')
        })
        if (@($runtimeInventory | Where-Object { $_.path -ceq 'gg-core-cli.exe' }).Count -ne 1) {
            throw 'Pinned package lacks CLI inventory entry'
        }
        foreach ($required in @('msvcp140.dll', 'vcomp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')) {
            if (@($runtimeInventory | Where-Object { $_.path -ieq $required }).Count -ne 1) {
                throw "Pinned package lacks required app-local runtime DLL: $required"
            }
        }
        if (@($installedManifest.files | Where-Object {
            $_.path -match '\.dll$' -and $_.path -match '/'
        }).Count -ne 0) { throw 'Nested DLL layout unsupported by this acceptance harness' }
    }
}
foreach ($label in $TraceLabels) {
    if (-not $labels.ContainsKey($label)) { throw 'Trace label has no matching daemon' }
}
# Never recursively erase an arbitrary caller-supplied output directory.
# A new run owns a fresh tree, with binaries staged only beneath it.
New-Item -ItemType Directory -Path $Out | Out-Null
$log = "$Out\stop.log"; $jsonl = "$Out\results.jsonl"
function Note($m) { "$(Get-Date -Format o) $m" | Tee-Object -FilePath $log -Append | Out-Null }
function Rec($h) { ($h | ConvertTo-Json -Compress -Depth 5) | Add-Content $jsonl; Note ('RESULT ' + ($h | ConvertTo-Json -Compress -Depth 5)) }

$bytes = New-Object byte[] 32; [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$token = [Convert]::ToBase64String($bytes)
$fox = 'The brown fox walks beside a clear river under a quiet blue sky. '
$long = 'Reply with the word READY after reading this note: ' + ($fox * 179)

function New-Ipc { $c = New-Object IO.Pipes.NamedPipeClientStream('.', $script:pipeName, [IO.Pipes.PipeDirection]::InOut, [IO.Pipes.PipeOptions]::Asynchronous); $c.Connect(10000); $c }
function Send-Ipc($c, $obj) { $data = [Text.Encoding]::UTF8.GetBytes(($obj | ConvertTo-Json -Compress -Depth 6)); $c.Write([BitConverter]::GetBytes([uint32]$data.Length), 0, 4); $c.Write($data, 0, $data.Length); $c.Flush() }
function Read-Exact($c, [int]$n, [int]$ms) {
    $buf = New-Object byte[] $n; $off = 0; $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($off -lt $n) { $left = $ms - [int]$sw.ElapsedMilliseconds; if ($left -le 0) { return $null }; $t = $c.ReadAsync($buf, $off, $n - $off); if (-not $t.Wait($left)) { return $null }; if ($t.Result -le 0) { return 'EOF' }; $off += $t.Result }
    , $buf
}
function Recv-Ipc($c, [int]$ms = 240000) {
    $h = Read-Exact $c 4 $ms; if ($null -eq $h) { return 'TIMEOUT' }; if ($h -is [string]) { return $h }
    $b = Read-Exact $c ([int][BitConverter]::ToUInt32($h, 0)) $ms; if ($null -eq $b) { return 'TIMEOUT' }; if ($b -is [string]) { return $b }
    [Text.Encoding]::UTF8.GetString($b) | ConvertFrom-Json
}
# After a terminal frame, ANY additional byte is a protocol violation, even
# if it is only part of the next frame's 4-byte length prefix. Recv-Ipc would
# mistake a partial header/payload timeout for silence; do not use it here.
function Probe-Late-Bytes($c, [int]$ms) {
    $buf = New-Object byte[] 1
    $read = $c.ReadAsync($buf, 0, 1)
    if (-not $read.Wait($ms)) { return 'TIMEOUT' }
    if ($read.Result -le 0) { return 'EOF' }
    'LATE_BYTES'
}
$script:rid = 1000
function Req([string]$prompt, [int]$max, [int]$timeoutMs = 0, [bool]$stream = $false) {
    $script:rid++; $p = [ordered]@{ max_tokens = $max; temperature = 0.0; top_p = 1.0; top_k = 1; stream = $stream }
    if ($timeoutMs -gt 0) { $p['timeout_ms'] = $timeoutMs }
    [ordered]@{ type = 'inference_request'; request_id = $script:rid; model_id = 'qwen'; prompt = $prompt; parameters = $p }
}
function Session { $c = New-Ipc; Send-Ipc $c ([ordered]@{ type = 'handshake'; token = $token; protocol_version = 'V1' }); $a = Recv-Ipc $c 15000; if ($a -is [string] -or $a.type -ne 'handshake_ack') { throw "auth failed" }; $c }
function Cpu { $script:d.Refresh(); $script:d.TotalProcessorTime.TotalMilliseconds }
# Guest contention: CPU time of every process other than the measured daemon (the other staged
# daemons are idle while one is measured; a busy one is recorded, not hidden). A snapshot keys
# each process by PID + start time; the delta counts only processes in both snapshots plus the
# whole CPU of new ones. Subtracting two plain sums went negative (-1.1 in WS1 n7-ws1-dedbe5d)
# whenever a process exited mid-interval and took its accumulated CPU out of the second sum.
function Other-Cpu {
    $snap = @{}
    foreach ($p in Get-Process) { if ($p.Id -ne $script:d.Id) { try { $snap["$($p.Id)@$($p.StartTime.Ticks)"] = $p.TotalProcessorTime.TotalMilliseconds } catch { } } }
    $snap
}
function Other-CpuDelta($before, $after) {
    $sum = 0.0
    foreach ($k in $after.Keys) { $d = $after[$k] - $(if ($before.ContainsKey($k)) { $before[$k] } else { 0.0 }); if ($d -gt 0) { $sum += $d } }
    $sum
}
# Host contention is not observable from the guest; the operator may tail a host-side load
# log into the guest, and its last line travels with each throughput row for the report.
function Host-Load {
    if (-not $HostLoadFile -or -not (Test-Path -LiteralPath $HostLoadFile -PathType Leaf)) { return $null }
    $line = Get-Content -LiteralPath $HostLoadFile -Tail 1 -ErrorAction SilentlyContinue
    if ($line) { [string]$line } else { $null }
}
$logicalCpus = [Environment]::ProcessorCount
# Work backwards from a real sample boundary. No interpolation or shared deltas.
function Test-QuietPair($samples) {
    $us = 0L; $ticks = 0L; $windows = 0
    for ($i = $samples.Count - 1; $i -ge 0; $i--) {
        $us += $samples[$i].us
        $ticks += $samples[$i].cpuTicks
        if ($ticks -ge 150000) { return $false }
        # One extra microsecond covers truncation of the two endpoint readings.
        if ($us -ge 100001) {
            $windows++
            if ($windows -eq 2) { return $true }
            $us = 0L; $ticks = 0L
        }
    }
    return $false
}
# Times relative to the stop stopwatch. The baseline CPU read precedes
# the send marker. Include overshoot, never interpolate or adjust D2.
function Stop-CpuBound($timer, $base, $marker, $begin, $ticks, $end) {
    if ($begin -lt $marker + 300000) {
        $delay = $marker + 300000 - $timer.Elapsed.TotalMilliseconds * 1000
        if ($delay -gt 0) { Start-Sleep -Milliseconds ([int][math]::Ceiling($delay / 1000)) }
        $begin = [long][math]::Floor($timer.Elapsed.TotalMilliseconds * 1000)
        $ticks = [long][math]::Round((Cpu) * 10000)
        $end = [long][math]::Ceiling($timer.Elapsed.TotalMilliseconds * 1000)
    }
    $initial = [long][math]::Round($base * 10000)
    if ($begin -lt $marker + 300000 -or $end -lt $begin -or $ticks -lt $initial) {
        throw 'Incomplete stop CPU counter coverage'
    }
    @{ stopMarkerUs = $marker; baselineTicks = $initial; endTicks = $ticks
       readBeginUs = $begin; readEndUs = $end; upperCpuTicks = $ticks - $initial
       overshootUs = $end - $marker - 300000; classification = 'DIAGNOSTIC_UPPER_BOUND' }
}

. (Join-Path $PSScriptRoot 'n7_stop_observer.ps1')
function Quiesce($t0, $cpu0, $marker = $null) {
    $capture = $null -ne $marker
    $endpoint = $null
    $observedMs = $t0.ElapsedMilliseconds
    $observedUnix = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $prev = [long][math]::Round((Cpu) * 10000)
    $startUs = [long][math]::Floor($t0.Elapsed.TotalMilliseconds * 1000)
    $previous = $startUs; $last = $observedMs; $confirmed = $null
    $samples = [Collections.Generic.List[object]]::new()
    while ($samples.Count -lt 3000 -and ($previous - $startUs) -lt 30000000) {
        Start-Sleep -Milliseconds 10
        if ($capture) { $begin = [long][math]::Floor($t0.Elapsed.TotalMilliseconds * 1000) }
        $now = [long][math]::Round((Cpu) * 10000)
        $at = [long][math]::Floor($t0.Elapsed.TotalMilliseconds * 1000)
        if ($capture -and $begin -ge $marker + 300000) {
            $endpoint = Stop-CpuBound $t0 $cpu0 $marker $begin $now ($at + 1)
            $capture = $false
        }
        $delta = $now - $prev
        if ($delta -lt 0 -or $at -le $previous) { throw 'Non-monotonic sample' }
        $samples.Add(@{ us = ($at - $previous); cpuTicks = $delta })
        if ($delta -gt 0) { $last = $t0.ElapsedMilliseconds }
        $prev = $now; $previous = $at
        if (Test-QuietPair $samples) {
            $confirmed = [math]::Ceiling(($at + 1) / 1000.0)
            break
        }
    }
    $result = @{ tailWallMs = $last; tailBound = 'conservativeUpperBound'
       cpuObservationStartMs = $observedMs; cpuObservationStartUnixMs = $observedUnix
       tailCpuMs = [math]::Round(($prev / 10000.0) - $cpu0)
       quiesced = ($null -ne $confirmed); samples = $samples.Count
       sampleStartUs = $startUs; cpuIntervals = $samples.ToArray()
       sampler = 'rolling-v2'; requestedIntervalMs = 10; confirmedQuietMs = $confirmed }
    if ($capture) { $endpoint = Stop-CpuBound $t0 $cpu0 $marker 0 0 0 }
    if ($endpoint) { $result.stopCpu300 = $endpoint }
    $result
}
function Read-StopFrames($c, $requestId, $timer) {
    $frames = @(); $ack = $null; $terminal = $null; $code = $null; $tokens = $null
    $accepted = $false
    while ($frames.Count -lt 2) {
        $f = Recv-Ipc $c 120000
        $elapsed = $timer.ElapsedMilliseconds
        if ($f -is [string]) { $frames += $f; break }
        if ($f.request_id -ne $requestId) { $frames += 'wrong_request'; break }
        $frames += $f.type
        if ($f.type -eq 'cancel_response') {
            $ack = $elapsed; $accepted = ($f.cancelled -eq $true)
        } elseif ($f.type -eq 'inference_response') {
            $terminal = $elapsed; $code = $f.error_code; $tokens = $f.tokens_generated
        }
    }
    @{ ackMs = $ack; ack = $accepted; terminalMs = $terminal
       frames = ($frames -join ','); errorCode = $code; tokens = $tokens }
}
function Infer([string]$prompt, [int]$max, [int]$timeoutMs = 0) {
    $c = Session; try { $sw = [Diagnostics.Stopwatch]::StartNew(); Send-Ipc $c (Req $prompt $max $timeoutMs); $r = Recv-Ipc $c; @{ r = $r; ms = $sw.ElapsedMilliseconds } } finally { $c.Dispose() }
}
function Prefill-Cancel([int]$afterMs) {
    $c = Session; $obs = $null
    try {
        if ($CollectStopCpuObserver) { $obs = Start-StopObserver }
        $req = Req $long 64; Send-Ipc $c $req; Start-Sleep -Milliseconds $afterMs
        if ($obs) { Arm-StopObserver $obs }
        $t0 = [Diagnostics.Stopwatch]::StartNew(); $cpu0 = Cpu; $sentUnix = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $marker = if ($CollectStopCpu300) { [long][math]::Ceiling($t0.Elapsed.TotalMilliseconds * 1000) }
        Send-Ipc $c ([ordered]@{ type = 'cancel_request'; request_id = $req.request_id })
        $reply = Read-StopFrames $c $req.request_id $t0
        $q = Quiesce $t0 $cpu0 $marker
        if ($obs) { $q.stopCpuObserver = Complete-StopObserver $obs }
        $reply.postTerminalRead = Probe-Late-Bytes $c 350
        $q + $reply + @{ kind = 'prefillCancel'; stopSentUnixMs = $sentUnix; tailClockOriginUnixMs = $sentUnix; afterMs = $afterMs; requestId = $req.request_id }
    } finally { if ($obs -and -not $obs.HasExited) { $obs.Kill() }; $c.Dispose() }
}
# Cancel while generating: short prompt, long output, stop after prefill is done.
function Decode-Cancel([int]$afterMs) {
    $c = Session; $obs = $null
    try {
        if ($CollectStopCpuObserver) { $obs = Start-StopObserver }
        $req = Req 'Write a long, detailed story about a river and the towns along it.' 400; Send-Ipc $c $req; Start-Sleep -Milliseconds $afterMs
        if ($obs) { Arm-StopObserver $obs }
        $t0 = [Diagnostics.Stopwatch]::StartNew(); $cpu0 = Cpu; $sentUnix = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $marker = if ($CollectStopCpu300) { [long][math]::Ceiling($t0.Elapsed.TotalMilliseconds * 1000) }
        Send-Ipc $c ([ordered]@{ type = 'cancel_request'; request_id = $req.request_id })
        $reply = Read-StopFrames $c $req.request_id $t0
        $q = Quiesce $t0 $cpu0 $marker
        if ($obs) { $q.stopCpuObserver = Complete-StopObserver $obs }
        $reply.postTerminalRead = Probe-Late-Bytes $c 350
        $q + $reply + @{ kind = 'decodeCancel'; stopSentUnixMs = $sentUnix; tailClockOriginUnixMs = $sentUnix; afterMs = $afterMs; requestId = $req.request_id }
    } finally { if ($obs -and -not $obs.HasExited) { $obs.Kill() }; $c.Dispose() }
}
# Both workers busy with a mid-length prompt; a third, queued request is cancelled.
# The busy requests must still succeed; the queued one must end cancelled with no work.
function Queued-Cancel {
    # Busy requests use the long prompt so they are still prefilling when the queued one is
    # cancelled (review); the report checks the queued request never reached the backend.
    $mid = $long
    $busy = @(Session; Session); $q = Session
    try {
        $b = @(); foreach ($c in $busy) { $r = Req $mid 4; Send-Ipc $c $r; $b += $r }
        Start-Sleep -Milliseconds 300; $qr = Req $mid 4; Send-Ipc $q $qr; Start-Sleep -Milliseconds 300
        $t0 = [Diagnostics.Stopwatch]::StartNew()
        Send-Ipc $q ([ordered]@{ type = 'cancel_request'; request_id = $qr.request_id })
        $reply = Read-StopFrames $q $qr.request_id $t0
        $busyOk = 0
        foreach ($c in $busy) { $f = Recv-Ipc $c 240000; if ($f -isnot [string] -and $f.type -eq 'inference_response' -and -not $f.error) { $busyOk++ } }
        $reply.postTerminalRead = Probe-Late-Bytes $q 350
        $reply + @{ kind = 'queuedCancel'; requestId = $qr.request_id; busyOk = $busyOk }
    } finally { foreach ($c in $busy + $q) { $c.Dispose() } }
}
function Prefill-Deadline([int]$timeoutMs) {
    $c = Session
    try {
        $sw = [Diagnostics.Stopwatch]::StartNew(); $req = Req $long 64 $timeoutMs; Send-Ipc $c $req
        $f = Recv-Ipc $c 120000; $answered = $sw.ElapsedMilliseconds
        if ($f.request_id -ne $req.request_id) { throw 'Deadline request mismatch' }
        # This CPU observation starts AFTER the terminal, not at deadline.
        $t0 = [Diagnostics.Stopwatch]::StartNew(); $cpu0 = Cpu; $observedUnix = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $q = Quiesce $t0 $cpu0
        # Earliest possible expiry is client start + budget. This is an upper
        # bound, never a substitute for the daemon's traced deadline anchor.
        $bound = $null
        if ($q.quiesced -and $answered -ge $timeoutMs) {
            $bound = [math]::Ceiling($sw.Elapsed.TotalMilliseconds - $timeoutMs)
        }
        $q.postTerminalRead = Probe-Late-Bytes $c 350
        $q + @{ deadlineToQuietUpperMs = $bound; kind = 'prefillDeadline'; stopSentUnixMs = $observedUnix; tailClockOriginUnixMs = $observedUnix; quiescenceOrigin = 'afterTerminal'; requestId = $req.request_id; timeoutMs = $timeoutMs; answeredAfterMs = $answered; errorCode = $f.error_code; tokens = $f.tokens_generated }
    } finally { $c.Dispose() }
}

# Real active-stream cancellation, no generated text logged. The first
# sanitized text frame proves decoding began before authenticated cancel.
function Stream-Cancel {
    $c = Session; $obs = $null
    try {
        if ($CollectStopCpuObserver) { $obs = Start-StopObserver }
        $req = Req 'Tell a long story about a river and its towns.' 400 0 $true
        $first = [Diagnostics.Stopwatch]::StartNew()
        Send-Ipc $c $req
        $started = $false; $firstMs = $null; $prefix = 0; $early = ''
        while ($prefix -lt 1000 -and $first.ElapsedMilliseconds -lt 60000) {
            $f = Recv-Ipc $c 15000
            if ($f -is [string]) { $early = $f; break }
            if ($f.type -ne 'stream_chunk' -or $f.request_id -ne $req.request_id -or $f.is_final -or $f.error) {
                $early = 'no active sanitized text stream'; break
            }
            $prefix++
            if ($f.text) { $started = $true; $firstMs = $first.ElapsedMilliseconds; break }
        }
        if (-not $started) {
            return @{ kind = 'streamCancel'; requestId = $req.request_id; started = $false
                prefixFrames = $prefix; firstTextMs = $firstMs; early = $early
                ack = $false; ackCount = 0; terminalCount = 0; terminalError = ''
                terminalMs = $null; ackMs = $null; lateFrames = 0
                dataAfterAck = 0; unexpectedFrames = 0; quiesced = $false }
        }
        if ($obs) { Arm-StopObserver $obs }
        $t0 = [Diagnostics.Stopwatch]::StartNew(); $cpu0 = Cpu
        $stopUnix = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $marker = if ($CollectStopCpu300) { [long][math]::Ceiling($t0.Elapsed.TotalMilliseconds * 1000) }
        Send-Ipc $c ([ordered]@{ type = 'cancel_request'; request_id = $req.request_id })
        $ack = $false; $ackCount = 0; $ackMs = $null
        $ends = 0; $terminalMs = $null; $err = ''; $terminalBeforeAck = $false
        $afterAck = 0; $afterFinal = 0; $unexpected = 0; $readOutcome = 'OK'
        $frames = @()
        for ($i = 0; $i -lt 100; $i++) {
            $f = Recv-Ipc $c 15000
            if ($f -is [string]) { $readOutcome = $f; break }
            if ($f.request_id -ne $req.request_id) { $unexpected++; break }
            $frames += $f.type
            if ($f.type -eq 'cancel_response') {
                $ackCount++
                $ack = ($ackCount -eq 1 -and $f.cancelled -eq $true)
                if ($null -eq $ackMs) { $ackMs = $t0.ElapsedMilliseconds }
            } elseif ($f.type -eq 'stream_chunk') {
                if ($f.is_final) {
                    $ends++
                    if ($null -eq $terminalMs) { $terminalMs = $t0.ElapsedMilliseconds }
                    $err = [string]$f.error
                    if (-not $ack) { $terminalBeforeAck = $true }
                } else {
                    if ($ack) { $afterAck++ }
                    if ($ends -gt 0) { $afterFinal++ }
                }
            } else { $unexpected++ }
            if ($ackCount -gt 1 -or $ends -gt 1 -or ($ack -and $ends -eq 1)) { break }
        }
        $late = 0; $post = 'SKIPPED'; $probePhase = 'SKIPPED'
        # Do not claim 'no late frames' from a 350ms read while native work
        # may still be running. First observe CPU quiescence (conservative
        # bound), then probe the same IPC stream for any buffered/delayed
        # frame. The receiver is not read during the quiescence observation.
        $q = Quiesce $t0 $cpu0 $marker
        if ($obs) { $q.stopCpuObserver = Complete-StopObserver $obs }
        if ($ack -and $ends -eq 1) {
            $probePhase = 'afterQuiescence'
            $post = Probe-Late-Bytes $c 350
            if ($post -ne 'TIMEOUT') { $late++ }
        }
        $q + @{ kind = 'streamCancel'; stopSentUnixMs = $stopUnix
            tailClockOriginUnixMs = $stopUnix; requestId = $req.request_id
            started = $started; firstTextMs = $firstMs; prefixFrames = $prefix
            ack = $ack; ackCount = $ackCount; ackMs = $ackMs
            terminalCount = $ends; terminalMs = $terminalMs
            terminalBeforeAck = $terminalBeforeAck; terminalError = $err
            dataAfterAck = $afterAck; dataAfterFinal = $afterFinal; lateFrames = $late; unexpectedFrames = $unexpected
            readOutcome = $readOutcome; postTerminalRead = $post; postTerminalProbePhase = $probePhase; frames = ($frames -join ',') }
    } finally { if ($obs -and -not $obs.HasExited) { $obs.Kill() }; $c.Dispose() }
}

# Stage every daemon first. Per configuration, every daemon (notably trace off vs on of one
# binary) is started on its own pipe, then the repetitions interleave DAEMON-INNER: rep k of
# each daemon runs back to back (revision 3; audit F7 interleaved per configuration only), so
# paired reps see the same guest/host contention. Idle daemons cost no CPU; each throughput
# row records the guest's non-daemon CPU share and the optional host load sample.
$staged = @()
foreach ($pair in $Daemons) {
    $label, $exe = $pair -split '=', 2
    $root = Join-Path $Out "stage-$label"
    New-Item -ItemType Directory -Path "$root\models\qwen" -Force | Out-Null
    if ($AllowUnpinnedHistorical) {
        Copy-Item -LiteralPath $exe -Destination "$root\gg-core-cli.exe"
        if ($RuntimeDir) { Copy-Item "$RuntimeDir\*.dll" $root }
    } else {
        foreach ($entry in $runtimeInventory) {
            $from = Join-Path $installedRoot $entry.path
            $dest = Join-Path $root $entry.path
            Copy-Item -LiteralPath $from -Destination $dest
            if ((Get-GgSha256 $dest) -cne $entry.sha256 -or
                (Get-Item -LiteralPath $dest).Length -ne [long]$entry.size) {
                throw "Staged runtime identity mismatch: $($entry.path)"
            }
        }
    }
    Copy-Item -LiteralPath $ModelPath -Destination "$root\models\qwen\model.gguf"
    $stagedModel = "$root\models\qwen\model.gguf"
    $stagedSize = (Get-Item -LiteralPath $stagedModel).Length
    $sha = (Get-FileHash -LiteralPath $stagedModel -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($stagedSize -ne $expectedModelBytes -or $sha -ne $expectedModelSha256) {
        throw 'Staged GGUF model identity changed during copy'
    }
    @{ model_id = 'qwen'; name = 'Qwen2.5-0.5B-Instruct Q4_K_M'; version = '9217f5db'; capabilities = @('text_generation'); sha256 = $sha; size_bytes = (Get-Item "$root\models\qwen\model.gguf").Length; architecture = 'gguf'; license = 'Apache-2.0' } | ConvertTo-Json | Set-Content "$root\models\qwen\manifest.json" -Encoding ascii
    $custody = 'historical-unpinned'
    $producer = $null
    $stagedRuntime = @()
    if (-not $AllowUnpinnedHistorical) {
        $custody = 'pinned-installed-package'
        $producer = $installedManifest.commit
        $stagedRuntime = @($runtimeInventory | ForEach-Object {
            @{ path = $_.path; sha256 = (Get-GgSha256 (Join-Path $root $_.path)); size = $_.size }
        })
    }
    Rec @{ kind = 'identity'; label = $label; exe = $exe; exe_sha256 = (Get-FileHash "$root\gg-core-cli.exe").Hash.ToLower(); model_sha256 = $sha; custody = $custody; manifest_sha256 = $ManifestSha256; producer = $producer; runtime_files = $stagedRuntime; trace_enabled = ($TraceLabels -contains $label) }
    $staged += , @($label, $root)
}
foreach ($ctx in $Contexts) { foreach ($t in $Threads) {
    $live = @()
    foreach ($sd in $staged) {
        $label, $root = $sd
        $tag = "$label-ctx$ctx-t$t"; $pipe = "gg184-$tag-" + [guid]::NewGuid().ToString('N')
        $env:CORE_AUTH_TOKEN = $token; $env:GG_CORE_SOCKET_PATH = "\\.\pipe\$pipe"
        $env:GG_CORE_N_CTX = "$ctx"; $env:GG_CORE_MAX_CONTEXT = "$ctx"; $env:GG_CORE_MAX_CONTEXT_TOKENS = "$ctx"; $env:GG_CORE_N_THREADS = "$t"; $env:GG_CORE_MAX_CONCURRENT = '2'
        if ($TraceLabels -contains $label) { $env:GG_CORE_STOP_TRACE = '1' }
        else { Remove-Item Env:GG_CORE_STOP_TRACE -ErrorAction SilentlyContinue }
        $proc = Start-Process -FilePath "$root\gg-core-cli.exe" -ArgumentList 'serve', '--model', 'models/qwen/model.gguf', '--model-id', 'qwen' -WorkingDirectory $root -RedirectStandardError "$Out\$tag.err" -RedirectStandardOutput "$Out\$tag.out" -NoNewWindow -PassThru
        foreach ($k in 'CORE_AUTH_TOKEN', 'GG_CORE_SOCKET_PATH', 'GG_CORE_N_CTX', 'GG_CORE_MAX_CONTEXT', 'GG_CORE_MAX_CONTEXT_TOKENS', 'GG_CORE_N_THREADS', 'GG_CORE_MAX_CONCURRENT', 'GG_CORE_STOP_TRACE') { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
        $null = $proc.Handle; $ready = $false
        for ($i = 0; $i -lt 480; $i++) { Start-Sleep -Milliseconds 250; if ((Get-Content "$Out\$tag.err" -Raw -ErrorAction SilentlyContinue) -match 'IPC server listening') { $ready = $true; break }; if ($proc.HasExited) { break } }
        Rec @{ kind = 'daemon'; tag = $tag; ready = $ready }
        if (-not $ready) {
            if (-not $proc.HasExited) { $proc.Kill() }
            foreach ($dm in $live) { if (-not $dm.proc.HasExited) { $dm.proc.Kill() } }
            throw "Native daemon not ready for $tag"
        }
        $live += , @{ tag = $tag; pipe = $pipe; proc = $proc }
    }
    for ($r = 0; $r -lt $Reps; $r++) { foreach ($dm in $live) {
        $tag = $dm.tag; $script:pipeName = $dm.pipe; $script:d = $dm.proc
        # Throughput with the contention observed around it: the daemon's own CPU share and
        # every other guest process's share of the same wall interval, plus the host sample.
        $other0 = Other-Cpu; $cpuA = Cpu; $wall = [Diagnostics.Stopwatch]::StartNew()
        $tp = Infer $long 24
        $wallMs = [math]::Max(1, $wall.ElapsedMilliseconds); $cpuB = Cpu; $other1 = Other-Cpu
        $den = [double]($wallMs * $logicalCpus)
        $outHash = if ($tp.r.output) { ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes([string]$tp.r.output)))).Replace('-', '').Substring(0, 16) } else { $null }
        Rec @{ kind = 'throughput'; tag = $tag; rep = $r; ms = $tp.ms; tokens = $tp.r.tokens_generated; ok = (-not $tp.r.error); outputSha = $outHash; guestOtherCpuPct = [math]::Round(100.0 * (Other-CpuDelta $other0 $other1) / $den, 1); daemonCpuPct = [math]::Round(100.0 * ($cpuB - $cpuA) / $den, 1); logicalCpus = $logicalCpus; hostLoad = (Host-Load) }
        Rec ((Prefill-Cancel (1500 + 500 * ($r % 3))) + @{ tag = $tag; rep = $r })
        Rec ((Prefill-Deadline (2000 + 500 * ($r % 3))) + @{ tag = $tag; rep = $r })
        Rec ((Decode-Cancel (2500 + 500 * ($r % 3))) + @{ tag = $tag; rep = $r })
        Rec ((Stream-Cancel) + @{ tag = $tag; rep = $r })
        Rec ((Queued-Cancel) + @{ tag = $tag; rep = $r })
        $rc = Infer 'Reply with one word: ok' 4; Rec @{ kind = 'recover'; tag = $tag; rep = $r; ok = (-not $rc.r.error); ms = $rc.ms; alive = (-not $script:d.HasExited) }
    } }
    foreach ($dm in $live) { if (-not $dm.proc.HasExited) { $dm.proc.Kill() } }; Start-Sleep 1
} }
Note 'done'; Set-Content "$Out\DONE" 'done'
