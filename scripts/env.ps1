# Shared by the other scripts: paths and a helper to find the board.
$ErrorActionPreference = 'Stop'
$Root = Split-Path $PSScriptRoot -Parent
$ArmGcc = Get-ChildItem "$Root\.tools\arm" -Recurse -Depth 3 -Filter 'arm-none-eabi-gcc.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
if ($ArmGcc) { $env:PICO_TOOLCHAIN_PATH = $ArmGcc.DirectoryName }

# 1209:0001: the piano firmware. 2E8A: Raspberry Pi SDK firmware. 239A:CAFE: the earlier Arduino firmware.
function Get-PianoPort {
    $dev = Get-PnpDevice -PresentOnly -Class Ports -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match 'VID_1209&PID_0001|VID_2E8A|VID_239A&PID_CAFE' }
    $ports = @($dev | ForEach-Object { if ($_.FriendlyName -match '\((COM\d+)\)') { $Matches[1] } })
    if ($ports.Count -gt 1) { throw "More than one RP2040 serial port: $($ports -join ', '). Unplug the others." }
    if ($ports.Count -eq 1) { return $ports[0] }
}
