# Builds the release, which is one file: dist\SimpleEQ.exe. People download it, and the Update
# button fetches the same file. Its SHA-256 is printed here; GitHub works it out again for the
# uploaded file, and that is what the Update button compares with.
#
# Needs Rust (https://rustup.rs) and the Visual Studio Build Tools with the Windows SDK.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$root\target" }
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }

# No Visual C++ runtime needed on the user's PC, and no folder names of this PC in the program.
# Later rules win, so the more specific folders come last.
# /Brepro leaves the build time out, so an unchanged module stays the same file and SimpleEQ does
# not ask for administrator rights to replace it.
$flags = @('-C', 'target-feature=+crt-static', '-C', 'link-arg=/Brepro', "--remap-path-prefix=$root=simpleeq",
    "--remap-path-prefix=$target=target", "--remap-path-prefix=$rustup=rustup", "--remap-path-prefix=$cargo=cargo")
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f

function Invoke-Cargo {
    cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed" }
}

$env:SIMPLEEQ_MODULE = $env:SIMPLEEQ_LIVE = $null
Invoke-Cargo build --release --locked -p simpleeq-apo
$env:SIMPLEEQ_MODULE = "$target\release\simpleeq_apo.dll"
Invoke-Cargo build --profile app --locked -p simpleeq-app
$env:SIMPLEEQ_MODULE = $null

$version = [regex]::Match((Get-Content "$root\crates\simpleeq-app\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
New-Item -ItemType Directory -Force "$root\dist" | Out-Null
$exe = "$root\dist\SimpleEQ.exe"
# A copy that is running cannot be overwritten, but it can be renamed.
Get-ChildItem "$root\dist" -Filter 'SimpleEQ.exe.*.old' | Remove-Item -Force -ErrorAction SilentlyContinue
if (Test-Path $exe) {
    try { $old = [IO.File]::OpenWrite($exe); $old.Close() } catch { Move-Item $exe "$exe.$(Get-Date -Format HHmmss).old" }
}
Copy-Item "$target\app\simpleeq.exe" $exe -Force
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
"$exe`nSimpleEQ $version, $([math]::Round((Get-Item $exe).Length / 1MB, 1)) MB, SHA-256 $hash"