# Checks USB-MIDI in both directions using scripted key presses. Mutes the speaker meanwhile.
. "$PSScriptRoot\env.ps1"
. "$PSScriptRoot\midi.ps1"
$script:failed = 0
function Assert-Equal($Name, $Got, $Want) {
    if ($Got -eq $Want) { "ok    $Name" } else { $script:failed++; "FAIL  $Name`n      got  $Got`n      want $Want" }
}
$s = New-Object System.IO.Ports.SerialPort (Get-PianoPort), 115200
$s.DtrEnable = $true; $s.Open()
function Send-Console([string]$Text, [int]$Ms = 100) { $s.Write("$Text`n"); Start-Sleep -Milliseconds $Ms; $s.ReadExisting() }
function Get-Sent { if ((Send-Console 'i') -match 'sent=(\d+)') { [int]$Matches[1] } }  # only the Rust version counts
function Get-Voices { if ((Send-Console 'i') -match 'voices=(\d+)') { [int]$Matches[1] } }
function Select-Sound([string]$Name) {
    for ($i = 0; $i -lt 4 -and (Send-Console 'i') -notmatch "sound=$Name"; $i++) { Send-Console 's' 300 | Out-Null }
}
[Midi]::Open('MT-68')
try {
    $volume = if ((Send-Console 'i') -match 'vol=(\d+)') { $Matches[1] } else { '60' }
    Send-Console 'v0' | Out-Null
    Select-Sound 'piano'
    Start-Sleep -Milliseconds 300; [Midi]::Take() | Out-Null
    $sent = Get-Sent; $received = [Midi]::Received
    Send-Console 'k60' 400 | Out-Null
    Assert-Equal 'key press reaches the PC' ([Midi]::Take()) '90 60 100, 80 60 0'
    Send-Console 'k84' 60 | Out-Null; Send-Console 'p' 300 | Out-Null
    Assert-Equal 'panic ends the note, then resets' ([Midi]::Take()) '90 84 100, 80 84 0, B0 64 0, B0 123 0, B0 120 0, E0 0 64'
    Start-Sleep -Milliseconds 400
    [Midi]::Send(0x643C90); [Midi]::Send(0x644090); Start-Sleep -Milliseconds 100
    Assert-Equal 'PC plays two notes' (Get-Voices) 2
    [Midi]::Send(0x003C90); [Midi]::Send(0x004080); Start-Sleep -Milliseconds 500
    Assert-Equal 'PC releases them' (Get-Voices) 0
    [Midi]::Send(0x643C90); Start-Sleep -Milliseconds 50; [Midi]::Send(0x007BB0); Start-Sleep -Milliseconds 500
    Assert-Equal 'all-notes-off from the PC' (Get-Voices) 0
    Assert-Equal 'nothing is echoed back' ([Midi]::Take()) ''
    Send-Console 'x150' 200 | Out-Null; Send-Console 'k60 64 67' 500 | Out-Null
    Assert-Equal 'piano: the hand keeps three released notes ringing' (Get-Voices) 3
    Start-Sleep -Milliseconds 1000
    Assert-Equal 'piano: they stop when the hand leaves' (Get-Voices) 0
    Assert-Equal 'piano: the pedal goes out over USB' ([Midi]::Take()) 'B0 64 127, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0, B0 64 0'
    Select-Sound 'theremin'
    Send-Console 'k60' 400 | Out-Null  # the note a hand alone will play
    [Midi]::Take() | Out-Null
    Send-Console 'x210' 1500 | Out-Null
    Assert-Equal 'theremin: hand halfway raises the last note half an octave' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 127 95, 90 60 100, 80 60 0'
    Send-Console 'k65' 400 | Out-Null
    Assert-Equal 'theremin: a key alone plays its own note' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 0 64, 90 65 100, 80 65 0'
    Send-Console 'k60' 300 | Out-Null; [Midi]::Take() | Out-Null
    Send-Console 'x210' 300 | Out-Null; Send-Console 'k60 64 67' 1300 | Out-Null
    Assert-Equal 'theremin: a chord bends together and the hand keeps it' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 127 95, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0'
    Send-Console 'x365' 1500 | Out-Null
    Assert-Equal 'theremin: the far zone returns the chord to its exact notes' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 0 64, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0'
    Select-Sound 'prisoner'; [Midi]::Take() | Out-Null
    Send-Console 'x210' 300 | Out-Null; Send-Console 'k71 74' 1300 | Out-Null
    Assert-Equal 'prisoner: the hand bends two notes together' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 127 95, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0, 90 71 100, 90 74 100, 80 71 0, 80 74 0'
    Send-Console 'x365' 1500 | Out-Null
    Assert-Equal 'prisoner: the far zone returns the notes to their exact pitch' ([Midi]::Take()) 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127, E0 0 64, 90 71 100, 90 74 100, 80 71 0, 80 74 0'
    if ($null -ne $sent) { Assert-Equal 'the PC got every message exactly once' ([Midi]::Received - $received) ((Get-Sent) - $sent) }
    Select-Sound 'piano'
} finally { Send-Console "v$volume" | Out-Null; [Midi]::Close(); $s.Close() }
if ($script:failed) { throw "$script:failed MIDI checks failed" }
