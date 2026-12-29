# Usage: scripts\build.ps1 [host|firmware|rust]   ("host" and "rust" also run the PC tests)
param([ValidateSet('host', 'firmware', 'rust')][string]$Target = 'firmware')
. "$PSScriptRoot\env.ps1"
$ErrorActionPreference = 'Continue'  # CMake writes status to stderr; exit codes decide success
if ($Target -eq 'rust') {
    # The Rust version of the firmware, in rust\. See rust\README.md.
    Push-Location "$Root\rust"
    try {
        cargo test -p pico-piano-core; if ($LASTEXITCODE) { throw 'tests failed' }
        cargo firmware; if ($LASTEXITCODE) { throw 'build failed' }
        foreach ($app in 'piano', 'probe') {
            cargo run --release -q -p uf2 -- "target\thumbv6m-none-eabi\release\$app" "target\$app.uf2"
            if ($LASTEXITCODE) { throw 'packing failed' }
        }
    } finally { Pop-Location }
    return
}
Push-Location $Root
try {
    # Ninja reruns CMake by itself when a CMakeLists.txt changes.
    if (-not (Test-Path "build\$Target\build.ninja")) { cmake --preset $Target; if ($LASTEXITCODE) { throw 'configure failed' } }
    cmake --build --preset $Target; if ($LASTEXITCODE) { throw 'build failed' }
    if ($Target -eq 'host') { ctest --preset host; if ($LASTEXITCODE) { throw 'tests failed' } }
} finally { Pop-Location }
