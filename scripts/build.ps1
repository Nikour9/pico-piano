# Usage: scripts\build.ps1 [host|firmware]   ("host" also runs the tests)
param([ValidateSet('host', 'firmware')][string]$Target = 'firmware')
. "$PSScriptRoot\env.ps1"
$ErrorActionPreference = 'Continue'  # CMake writes status to stderr; exit codes decide success
Push-Location $Root
try {
    # Ninja reruns CMake by itself when a CMakeLists.txt changes.
    if (-not (Test-Path "build\$Target\build.ninja")) { cmake --preset $Target; if ($LASTEXITCODE) { throw 'configure failed' } }
    cmake --build --preset $Target; if ($LASTEXITCODE) { throw 'build failed' }
    if ($Target -eq 'host') { ctest --preset host; if ($LASTEXITCODE) { throw 'tests failed' } }
} finally { Pop-Location }
