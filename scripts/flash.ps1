# Usage: scripts\flash.ps1 [app | file.uf2]   Reboots the board into its bootloader and copies the UF2.
param([string]$App = 'piano')
. "$PSScriptRoot\env.ps1"
$uf2 = if ($App -like '*.uf2') { $App } else { "$Root\build\firmware\firmware\$App\$App.uf2" }
if (-not (Test-Path $uf2)) { throw "Not built: $uf2" }

function Get-BootDrive {
    Get-Volume | Where-Object { $_.FileSystemLabel -eq 'RPI-RP2' -and $_.DriveLetter } | Select-Object -First 1
}
function Wait-Until([scriptblock]$Test, [int]$Seconds) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) { $r = & $Test; if ($r) { return $r }; Start-Sleep -Milliseconds 200 }
}

if (-not (Get-BootDrive)) {
    $port = Get-PianoPort
    if (-not $port) { throw 'No board found. Hold BOOT while plugging it in, then run this again.' }
    Write-Output "Asking $port to enter its bootloader"
    # Opening the port at 1200 baud is the reboot request. The port vanishes, so errors here are normal.
    $s = New-Object System.IO.Ports.SerialPort $port, 1200
    try { $s.Open(); $s.DtrEnable = $true; Start-Sleep -Milliseconds 100; $s.DtrEnable = $false; $s.Close() } catch { }
}
$drive = Wait-Until { Get-BootDrive } 15
if (-not $drive) { throw 'Bootloader drive did not appear. Hold BOOT while plugging the board in, then run this again.' }
$letter = "$($drive.DriveLetter):"
Get-Content "$letter\INFO_UF2.TXT"
Copy-Item $uf2 "$letter\"
# Windows reports the copy as done before the board has written it all, so allow for the size.
$wait = 20 + [int]((Get-Item $uf2).Length / 40KB)
Write-Output "Writing. Keep the USB cable plugged in (waiting up to $wait s)"
$port = Wait-Until { Get-PianoPort } $wait
if (-not $port) { throw 'The board did not restart. Unplug it, plug it in while holding BOOT, and run this again.' }
Write-Output "Running on $port"
