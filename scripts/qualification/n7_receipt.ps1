# #184 receipt helpers, dot-sourced by n7_packaged_stop_tail.ps1. They record; they decide
# nothing: no threshold, quiet window or counting rule lives here.

# One JSON object as one line. An escaped ESC (U+001B) and any CSI sequence that follows it
# are removed from string values and counted, so a terminal colour code in a recorded string
# cannot reach the evidence file. The lookbehind keeps a literal backslash followed by the
# text "u001b" (an even run of backslashes) untouched.
function ConvertTo-JsonLine($row) {
    $json = $row | ConvertTo-Json -Compress -Depth 6
    $pattern = '(?<=(?<!\\)(?:\\\\)*)\\u001[bB](?:\[[0-9;?]*[ -/]*[@-~])?'
    $found = [regex]::Matches($json, $pattern).Count
    @{ json = [regex]::Replace($json, $pattern, ''); stripped = $found }
}

# UTF-8 without a byte-order mark and LF line ends, whatever the PowerShell edition's default
# is. (Add-Content in Windows PowerShell 5.1 writes the ANSI code page.)
function Add-JsonLine([string]$path, [string]$json) {
    if ($json.IndexOf("`n") -ge 0 -or $json.IndexOf("`r") -ge 0) { throw 'JSON line contains a line break' }
    [IO.File]::AppendAllText($path, $json + "`n", (New-Object Text.UTF8Encoding $false))
}

# OpenMP runtime variables of THIS process, which the directly spawned daemon inherits.
# Every variable named OMP_*, GOMP_* or KMP_* in the environment block is listed, plus the
# fixed names below when absent. A value is recorded verbatim only when it is short and in
# a conservative character set; anything else is recorded as its SHA-256.
function Get-OmpEnvironment {
    $fixed = @('OMP_WAIT_POLICY', 'OMP_NUM_THREADS', 'OMP_PROC_BIND', 'OMP_PLACES', 'OMP_DYNAMIC',
        'OMP_SCHEDULE', 'OMP_THREAD_LIMIT', 'OMP_STACKSIZE', 'OMP_MAX_ACTIVE_LEVELS', 'OMP_NESTED',
        'GOMP_SPINCOUNT', 'GOMP_CPU_AFFINITY', 'KMP_BLOCKTIME', 'KMP_AFFINITY')
    $block = [Environment]::GetEnvironmentVariables()
    $values = @{}
    foreach ($name in $fixed) { $values[$name] = $null }
    foreach ($key in $block.Keys) {
        if ([string]$key -match '^(OMP|GOMP|KMP)_') { $values[([string]$key).ToUpperInvariant()] = [string]$block[$key] }
    }
    foreach ($name in ($values.Keys | Sort-Object)) {
        $value = $values[$name]
        if ($null -eq $value) { @{ name = $name; state = 'absent' } }
        elseif ($value -eq '') { @{ name = $name; state = 'empty' } }
        elseif ($value -cmatch '^[A-Za-z0-9_.,:{}()=+ -]{1,64}$') { @{ name = $name; state = 'set'; value = $value } }
        else { @{ name = $name; state = 'set'; valueSha256 = (Get-TextSha256 $value) } }
    }
}

function Get-TextSha256([string]$text) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($text)))).Replace('-', '').ToLowerInvariant() }
    finally { $sha.Dispose() }
}

# The daemon's own startup report, read from its stderr with a closed pattern. $null when
# the daemon did not print it (older builds); never a raw log line.
function Get-OmpPolicyLine([string]$errPath) {
    $text = Get-Content -LiteralPath $errPath -Raw -ErrorAction SilentlyContinue
    if (-not $text) { return $null }
    $m = [regex]::Match($text, 'OpenMP wait policy: (absent|passive|active|other|non_unicode) \(origin=(inherited|absent)\)')
    if ($m.Success) { @{ policy = $m.Groups[1].Value; origin = $m.Groups[2].Value } } else { $null }
}

# Warm-up marker. The first cancel this harness process sends runs cold client code and has
# been observed to miss the observer's 2 ms send tolerance. Each row that sent a cancel
# records its position: 0 = first cancel of the invocation / first cancel to this daemon.
# Marker only. Whether a marked row counts is an owner decision made elsewhere.
$script:cancelsSent = 0
$script:cancelsByDaemon = @{}
function Get-CancelMarker($row, [string]$tag) {
    if ([string]$row.kind -notmatch 'Cancel$' -or $row.started -eq $false) { return @{} }
    $perDaemon = [int]$script:cancelsByDaemon[$tag]
    $marker = @{ cancelIndexInvocation = $script:cancelsSent; cancelIndexDaemon = $perDaemon }
    $script:cancelsSent++
    $script:cancelsByDaemon[$tag] = $perDaemon + 1
    $marker
}

# Repetition identity shared by every measurement row of one invocation.
function Get-RowContext([string]$tag, [int]$rep, [int]$invocationRep) {
    @{ tag = $tag; rep = $rep; invocationRep = $invocationRep; invocationId = $script:invocationId }
}
