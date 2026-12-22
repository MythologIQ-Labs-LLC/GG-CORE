# Authenticated named-pipe IPC client for n7_packaged_stop_tail.ps1 (moved unchanged from
# that file; the functions are those of ggcore-qual-smoke.ps1). Dot-sourced: New-Ipc reads
# $script:pipeName, Session reads $token and Req advances $script:rid in the harness scope.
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
function Req([string]$prompt, [int]$max, [int]$timeoutMs = 0, [bool]$stream = $false) {
    $script:rid++; $p = [ordered]@{ max_tokens = $max; temperature = 0.0; top_p = 1.0; top_k = 1; stream = $stream }
    if ($timeoutMs -gt 0) { $p['timeout_ms'] = $timeoutMs }
    [ordered]@{ type = 'inference_request'; request_id = $script:rid; model_id = 'qwen'; prompt = $prompt; parameters = $p }
}
function Session { $c = New-Ipc; Send-Ipc $c ([ordered]@{ type = 'handshake'; token = $token; protocol_version = 'V1' }); $a = Recv-Ipc $c 15000; if ($a -is [string] -or $a.type -ne 'handshake_ack') { throw "auth failed" }; $c }
