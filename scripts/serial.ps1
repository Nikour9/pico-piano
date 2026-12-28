# Usage: scripts\serial.ps1 [-Send text] [-Seconds n]   Sends commands, prints what comes back.
param([string]$Send = '', [double]$Seconds = 1.5)
. "$PSScriptRoot\env.ps1"
$port = Get-PianoPort
if (-not $port) { throw 'No board found.' }
$s = New-Object System.IO.Ports.SerialPort $port, 115200
$s.DtrEnable = $true
$s.Open()
try {
    if ($Send) { $s.Write("$Send`n") }
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        if ($s.BytesToRead) { [Console]::Out.Write($s.ReadExisting()) } else { Start-Sleep -Milliseconds 10 }
    }
} finally { $s.Close() }
