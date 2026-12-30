# Writes THIRD-PARTY-LICENSES.txt: every library inside SimpleEQ, with its license text.
# Run it again whenever Cargo.lock changes.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root

$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | Out-String | ConvertFrom-Json
$byId = @{}
foreach ($p in $meta.packages) { $byId["$($p.name) $($p.version)"] = $p }

# Only what ends up in the program, not the tools that build it.
$used = foreach ($crate in 'simpleeq-app', 'simpleeq-apo') {
    cargo tree -p $crate -e normal --target x86_64-pc-windows-msvc --prefix none --locked --format '{p}'
}
$packages = $used | ForEach-Object { if ($_ -match '^(\S+) v(\S+)') { "$($Matches[1]) $($Matches[2])" } } |
    Sort-Object -Unique | ForEach-Object { $byId[$_] } | Where-Object { $_ -and $_.source }

# The same text is often shared by many libraries, so each is printed once.
$texts = [ordered]@{}
$list = foreach ($p in $packages) {
    $dir = Split-Path $p.manifest_path
    $files = Get-ChildItem $dir -Recurse -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|OFL|UFL)' }
    foreach ($f in $files) {
        $text = ([IO.File]::ReadAllText($f.FullName) -replace "`r", '').Trim()
        if (-not $texts.Contains($text)) { $texts[$text] = New-Object Collections.Generic.List[string] }
        if (-not $texts[$text].Contains($p.name)) { $texts[$text].Add($p.name) }
    }
    "  $($p.name) $($p.version) ($($p.license))"
}

$out = New-Object Text.StringBuilder
[void]$out.Append("SimpleEQ contains these libraries. Thank you to everyone who made them.`n`n$($list -join "`n")`n")
foreach ($t in $texts.GetEnumerator()) {
    [void]$out.Append("`n$('=' * 80)`n$($t.Value -join ', ')`n$('=' * 80)`n`n$($t.Key)`n")
}
# Data and algorithms that are not libraries of their own.
foreach ($f in Get-ChildItem "$root\scripts\notices" -Filter *.txt | Sort-Object Name) {
    [void]$out.Append("`n$('=' * 80)`n$($f.BaseName)`n$('=' * 80)`n`n$(([IO.File]::ReadAllText($f.FullName) -replace "`r", '').Trim())`n")
}
# Some libraries name their license without shipping its text; the texts themselves are above.
$bare = $packages | Where-Object { $n = $_.name; -not ($texts.Values | Where-Object { $_.Contains($n) }) }
if ($bare) {
    [void]$out.Append("`n$('=' * 80)`nLibraries that come without a license file`n$('=' * 80)`n`n")
    foreach ($p in $bare) {
        $who = if ($p.authors) { ", by $($p.authors -replace '\s*<[^>]*>' -join ', ')" }
        [void]$out.Append("$($p.name) $($p.version)$who`n  License: $($p.license)`n  $($p.repository)`n")
    }
}
[IO.File]::WriteAllText("$root\THIRD-PARTY-LICENSES.txt", $out.ToString(), (New-Object Text.UTF8Encoding $false))
"$(@($packages).Count) libraries, $($texts.Count) different texts"
