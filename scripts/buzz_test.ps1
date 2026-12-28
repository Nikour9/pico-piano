# Plays five sounds without touching the keys, to find where a chord buzz comes from.
. "$PSScriptRoot\env.ps1"
. "$PSScriptRoot\midi.ps1"
$s = New-Object System.IO.Ports.SerialPort (Get-PianoPort), 115200
$s.DtrEnable = $true; $s.Open()
function Send-Console([string]$Text) { $s.Write("$Text`n"); Start-Sleep -Milliseconds 150; $s.ReadExisting() }
function Invoke-Sound([string]$Label, [int]$Volume, [int[]]$Notes) {
    Send-Console "v$Volume" | Out-Null
    Write-Host $Label
    foreach ($n in $Notes) { [Midi]::Send(0x640090 -bor ($n -shl 8)) }
    Start-Sleep -Seconds 4
    foreach ($n in $Notes) { [Midi]::Send(0x000080 -bor ($n -shl 8)) }
    Start-Sleep -Milliseconds 1200
}
$before = if ((Send-Console 'i') -match 'vol=(\d+)') { $Matches[1] } else { '50' }
[Midi]::Open('MT-68')
try {
    Invoke-Sound '1. Chord, quiet' 25 48, 52, 55
    Invoke-Sound '2. Same chord, normal volume' 50 48, 52, 55
    Invoke-Sound '3. ONE note, turned up to the same peak as that chord' 74 48
    Invoke-Sound '4. Low chord, normal volume' 50 36, 40, 43
    Write-Host '   Now press a hand firmly on the case near the speaker...'
    Start-Sleep -Seconds 3
    Invoke-Sound '5. Low chord again, with your hand on the case' 50 36, 40, 43
} finally { Send-Console "p`nv$before" | Out-Null; [Midi]::Close(); $s.Close() }
