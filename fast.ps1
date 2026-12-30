# Quick build for trying out a change: dist\SimpleEQ-test.exe in seconds instead of minutes.
# Only what changed is compiled, with less optimization. Use scripts\build-release.ps1 for a version
# that others get.
#
# Keep SimpleEQ-test.exe open: it takes over a new build by itself, on the same page and place.
# Colours, sizes and letters need no build at all: save crates\simpleeq-app\src\ui\design.json and look.
#
#   .\fast.ps1         build
#   .\fast.ps1 -Test   build, and run the tests of the program at the same time
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
Set-Location $root
if (Test-Path "$root\_rust") { . "$root\dev.ps1" }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$clock = [Diagnostics.Stopwatch]::StartNew()

# The part inside Windows comes from the last full build, so trying things out never asks for
# administrator rights.
$module = "$target\release\simpleeq_apo.dll"
if (-not (Test-Path $module)) { throw 'Run scripts\build-release.ps1 once first' }

$tests = if ($Test) {
    Start-Job -ArgumentList $root {
        param($root)
        Set-Location $root
        if (Test-Path "$root\_rust") { . "$root\dev.ps1" }
        $out = cargo test --workspace --locked --no-fail-fast --message-format short 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
        $passed = 0
        $out | ForEach-Object { if ($_ -match 'test result: \w+\. (\d+) passed') { $passed += [int]$Matches[1] } }
        for ($i = 0; $i -lt $out.Count; $i++) {
            if ($out[$i] -match '\.\.\. FAILED|: error') { $out[$i] }
            if ($out[$i] -match 'panicked') { $out[$i..($i + 4)] }
        }
        "tests: $passed passed, exit code $code"
    }
}

$env:SIMPLEEQ_MODULE = $module
# The program then watches this file, and itself: an open one starts anew when it finds a newer build.
$env:SIMPLEEQ_LIVE = "$root\crates\simpleeq-app\src\ui\design.json"
$ErrorActionPreference = 'Continue' # cargo reports its progress as errors
$out = cargo build --profile fast --locked -p simpleeq-app --message-format short 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
$env:SIMPLEEQ_MODULE = $env:SIMPLEEQ_LIVE = $null
$out | Where-Object { $_ -match ': (error|warning)|^error' }
if ($code -eq 0) {
    New-Item -ItemType Directory -Force "$root\dist" | Out-Null
    $exe = "$root\dist\SimpleEQ-test.exe"
    # A copy that is running cannot be overwritten, but it can be renamed.
    Get-ChildItem "$root\dist" -Filter 'SimpleEQ-test.exe.*.old' | Remove-Item -Force -ErrorAction SilentlyContinue
    if (Test-Path $exe) {
        try { $old = [IO.File]::OpenWrite($exe); $old.Close() } catch { Move-Item $exe "$exe.$(Get-Date -Format HHmmss).old" }
    }
    Copy-Item "$target\fast\simpleeq.exe" $exe -Force
    '{0} ready after {1:N0} s' -f $exe, $clock.Elapsed.TotalSeconds
}
if ($tests) { Receive-Job $tests -Wait -AutoRemoveJob; 'all done after {0:N0} s' -f $clock.Elapsed.TotalSeconds }
exit $code
