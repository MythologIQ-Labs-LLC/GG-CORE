# Model-free. Parse the entire file and execute only the two measurement helpers.
$ErrorActionPreference = 'Stop'
$path = Join-Path $PSScriptRoot 'n7_packaged_stop_tail.ps1'
$tokens = $null
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw ($errors.Message -join '; ') }
foreach ($name in @('Read-StopFrames', 'Quiesce')) {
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
$cpuIn = [Collections.Generic.Queue[int]]::new()
foreach ($value in @(0, 20, 21, 22)) { $cpuIn.Enqueue($value) }
function Cpu { $cpuIn.Dequeue() }
$q = Quiesce $timer 0
$record = ($q + $reply) | ConvertTo-Json -Depth 5 -Compress | ConvertFrom-Json
if (-not $record.quiesced -or $record.samples -ne 3 -or $record.cpuIntervals.Count -ne 3 -or
    $record.confirmedQuietMs -le $record.tailWallMs -or $record.cpuIntervals[0].cpuMs -ne 20) {
    throw 'Confirmation did not include the two quiet intervals'
}
'PASS model-free D2 helpers only'
