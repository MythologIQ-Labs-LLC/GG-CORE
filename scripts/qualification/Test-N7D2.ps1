# Model-free. Parse the entire file and execute only the measurement helpers.
$ErrorActionPreference = 'Stop'
$path = Join-Path $PSScriptRoot 'n7_packaged_stop_tail.ps1'
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw ($errors.Message -join '; ') }
foreach ($name in @('Read-StopFrames', 'Test-QuietPair', 'Stop-CpuBound', 'Quiesce')) {
    $definitions = @($ast.FindAll({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true))
    if ($definitions.Count -ne 1) { throw "Expected one definition of $name" }
    . ([scriptblock]::Create($definitions[0].Extent.Text))
}
$timer = [Diagnostics.Stopwatch]::StartNew()
$framesIn = [Collections.Generic.Queue[object]]::new()
function Recv-Ipc($connection, $timeout) {
    Start-Sleep -Milliseconds 15
    $framesIn.Dequeue()
}
$framesIn.Enqueue(@{ request_id = 10; type = 'cancel_response'; cancelled = $true })
$framesIn.Enqueue(@{ request_id = 10; type = 'inference_response'; error_code = 'cancelled'; tokens_generated = 0 })
$reply = Read-StopFrames 'fixture' 10 $timer
if (-not $reply.ack -or $reply.terminalMs -le $reply.ackMs -or $reply.errorCode -ne 'cancelled') {
    throw 'Incorrect ACK/terminal timing'
}
$framesIn.Enqueue(@{ request_id = 11; type = 'cancel_response'; cancelled = $true })
$wrong = Read-StopFrames 'fixture' 10 $timer
if ($wrong.ack -or $wrong.frames -ne 'wrong_request') { throw 'Request identity mismatch accepted' }
$window = @{ us = 100001; cpuTicks = 0 }
$busy = @{ us = 100001; cpuTicks = 150000 }
$short = @{ us = 99999; cpuTicks = 0 }
if (Test-QuietPair @($window, $short)) { throw 'Short confirmation' }
if (Test-QuietPair @($window, $busy)) { throw '15 ms counted as quiet' }
if (-not (Test-QuietPair @($busy, $window, $window))) { throw 'Missed quiet pair' }
function Cpu { 0 }
$q = Quiesce $timer 0
$record = ($q + $reply) | ConvertTo-Json -Depth 5 -Compress | ConvertFrom-Json
if (-not $record.quiesced -or $record.cpuIntervals.Count -ne $record.samples -or
    $record.confirmedQuietMs -lt (200 + $record.sampleStartUs / 1000.0) -or
    -not (Test-QuietPair $record.cpuIntervals)) {
    throw 'Confirmation did not include two complete quiet windows'
}
if ($q.ContainsKey('stopCpu300')) { throw 'Diagnostic active without opt-in' }
$timer.Restart()
$bound = Stop-CpuBound $timer 0 0 0 0 0
if ($bound.readBeginUs -lt 300000 -or $bound.upperCpuTicks -ne 0) { throw 'Short window' }
$timer.Restart()
$diag = Quiesce $timer 0 0
$copy = $diag | ConvertTo-Json -Depth 5 | ConvertFrom-Json
if ($copy.stopCpu300.readBeginUs -lt 300000 -or $copy.stopCpu300.upperCpuTicks -ne 0) {
    throw 'Missing counter coverage'
}
$sum = ($copy.cpuIntervals | Measure-Object -Property us -Sum).Sum
if ($copy.confirmedQuietMs -ne [math]::Ceiling(($copy.sampleStartUs + $sum + 1) / 1000.0)) {
    throw 'Diagnostic wait altered confirmation'
}
$late = Stop-CpuBound $timer 10 500 305000 140000 305100
if ($late.overshootUs -ne 4600 -or $late.upperCpuTicks -ne 40000) { throw 'Incorrect CPU bound' }
try {
    Stop-CpuBound $timer 10 0 301000 99999 301100
    throw 'Counter regression accepted'
} catch {
    if ($_.Exception.Message -ne 'Incomplete stop CPU counter coverage') { throw }
}
'PASS model-free D2 helpers only'
