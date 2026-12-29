# Checks on the connected board that volume and sound survive restarts and hangs of either core.
# Puts back what was there.
. "$PSScriptRoot\env.ps1"
$script:failed = 0
function Assert($Name, [bool]$Ok, $Got) {
    if ($Ok) { "ok    $Name" } else { $script:failed++; "FAIL  $Name`n      got $Got" }
}
$script:s = $null
function Open-Board {
    for ($i = 0; $i -lt 40; $i++) {
        try {
            $script:s = New-Object System.IO.Ports.SerialPort (Get-PianoPort), 115200
            $script:s.DtrEnable = $true; $script:s.Open(); return
        } catch { Start-Sleep -Milliseconds 250 }
    }
    throw 'The board did not come back.'
}
function Send-Console([string]$Text, [int]$Ms = 100) { $script:s.Write("$Text`n"); Start-Sleep -Milliseconds $Ms; $script:s.ReadExisting() }
function Get-State {
    $t = Send-Console 'i' 150
    if ($t -notmatch '(?s)reset=(\S+) sound=(\w+).*missed=(\d+) blocks=(\d+).*vol=(\d+).*state=(\w+) kept=(\d+)/(\w+) saves=(\d+) room=(\d+) write_max=(\d+)us') { throw "No status: $t" }
    $m = $Matches
    [pscustomobject]@{ Reset = $m[1]; Sound = $m[2]; Missed = [int]$m[3]; AudioSeconds = [int]$m[4] / 750; Volume = [int]$m[5]; State = $m[6]
        Kept = "$($m[7])/$($m[8])"; Saves = [int]$m[9]; Room = [int]$m[10]; WriteUs = [int]$m[11] }
}
function Select-Sound([string]$Name) { for ($i = 0; $i -lt 4 -and (Get-State).Sound -ne $Name; $i++) { Send-Console 's' 200 | Out-Null } }
function Restart-Board([string]$How) {
    $script:sent = Get-Date
    try { $script:s.Write("$How`n"); Start-Sleep -Milliseconds 100; $script:s.Close() } catch { }
    Start-Sleep -Milliseconds 1500; Open-Board; Start-Sleep -Milliseconds 300
}

Open-Board
$first = Get-State
try {
    foreach ($case in @(@(25, 'prisoner', 'R'), @(30, 'organ', 'R'), @(35, 'theremin', 'W'), @(40, 'prisoner', 'A'), @(20, 'piano', 'A'))) {
        $volume, $sound, $how = $case
        Select-Sound $sound; Send-Console "v$volume" | Out-Null; Send-Console 'm' 2600 | Out-Null
        Restart-Board $how
        $now = Get-State
        $silent = ((Get-Date) - $script:sent).TotalSeconds - $now.AudioSeconds  # from the command until audio ran again
        $name, $reason = @{ R = 'a restart', 'power-on'; W = 'a main-loop hang', 'main-loop-stall'; A = 'an audio hang', 'audio-core-stall' }[$how]
        Assert "volume $volume and $sound survive $name (audio back after $($silent.ToString('0.0')) s)" ($now.Volume -eq $volume -and $now.Sound -eq $sound -and
            $now.State -eq 'ok' -and $now.Reset -eq $reason -and $now.Missed -eq 0) $now
    }
    $before = Get-State
    Send-Console 'v5' | Out-Null; Send-Console 's' 1600 | Out-Null
    Assert 'changes from the console are not saved' ((Get-State).Saves -eq $before.Saves) (Get-State)

    # A save must wait while piano notes are being read from flash, then happen by itself.
    Select-Sound 'piano'; Send-Console 'v15' | Out-Null; Send-Console 'h1' | Out-Null
    Send-Console 'k48 55 60 64' 300 | Out-Null; Send-Console 'm' 1600 | Out-Null
    $during = Get-State
    Assert 'a save waits while the piano rings' ($during.State -eq 'waiting' -and $during.Saves -eq $before.Saves) $during
    Send-Console 'h0' 2000 | Out-Null
    $after = Get-State
    Assert 'and is done once it is quiet' ($after.State -eq 'ok' -and $after.Saves -eq $before.Saves + 1 -and $after.Kept -eq '15/piano') $after
    Assert 'no audio block missed' ($after.Missed -eq 0) $after

    # The worst moment: a chord ringing from flash, and a change that could not be saved yet.
    Send-Console 'h1' | Out-Null; Send-Console 'k48 55 60 64' 300 | Out-Null
    Send-Console 'v25' | Out-Null; Send-Console 'm' 1300 | Out-Null
    $during = Get-State
    Restart-Board 'A'
    $now = Get-State
    Assert 'an audio hang during a chord keeps the last saved settings' ($during.State -eq 'waiting' -and $now.Reset -eq 'audio-core-stall' -and
        $now.Kept -eq '15/piano' -and $now.Volume -eq 15 -and $now.State -eq 'ok') $now
    "      longest pause for a save: $($after.WriteUs) us, room for $($after.Room) more before the next start"
} finally {
    $volume, $sound = $first.Kept -split '/'
    Select-Sound $sound; Send-Console "v$volume" | Out-Null; Send-Console 'm' 2600 | Out-Null
    "      put back: $((Get-State).Kept)"
    $script:s.Close()
}
if ($script:failed) { throw "$script:failed settings checks failed" }
