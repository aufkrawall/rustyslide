#requires -Version 7
<#
Builds the release zip into dist/: the exe, the license and third-party notices.
Local paths are remapped so the binary does not carry the builder's user name or folders,
and the script fails if any of them still shows up.
#>
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
$target = 'x86_64-pc-windows-msvc'
$cargoHome = $env:CARGO_HOME ? $env:CARGO_HOME : (Join-Path $env:USERPROFILE '.cargo')

# Later remaps win, so the more specific folders come last. The CRT is linked statically so the
# exe runs without the Visual C++ redistributable.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$env:USERPROFILE=~"
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$root=."
    '-Ctarget-feature=+crt-static'
) -join [char]0x1f
cargo build --release --locked --target $target

$exe = Join-Path $root "target/$target/release/rustyslide.exe"
$bytes = [IO.File]::ReadAllBytes($exe)
$views = @(
    [Text.Encoding]::Latin1.GetString($bytes)
    [Text.Encoding]::Unicode.GetString($bytes)
    [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
)
foreach ($needle in @($env:USERPROFILE, $root, $cargoHome, "\$env:USERNAME\", "/$env:USERNAME/")) {
    foreach ($view in $views) {
        if ($view.Contains($needle, [StringComparison]::OrdinalIgnoreCase)) {
            throw "The exe contains a local path or user name (match $($needle.Length) chars long)."
        }
    }
}

$metadata = cargo metadata --format-version 1 --locked --filter-platform $target | ConvertFrom-Json
$packages = @{}
foreach ($p in $metadata.packages) { $packages[$p.id] = $p }
$nodes = @{}
foreach ($n in $metadata.resolve.nodes) { $nodes[$n.id] = $n }

# Only what ends up in the exe: normal dependencies, not dev or build ones.
$seen = [Collections.Generic.HashSet[string]]::new()
$queue = [Collections.Generic.Queue[string]]::new()
$queue.Enqueue($metadata.resolve.root)
while ($queue.Count) {
    foreach ($dep in $nodes[$queue.Dequeue()].deps) {
        $normal = $dep.dep_kinds | Where-Object { -not $_.kind }
        if ($normal -and $seen.Add($dep.pkg)) { $queue.Enqueue($dep.pkg) }
    }
}

$pattern = '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|THIRD_PARTY_NOTICES)'
$texts = [ordered]@{}
foreach ($p in ($seen | ForEach-Object { $packages[$_] } | Sort-Object name, version)) {
    $dir = Split-Path $p.manifest_path -Parent
    $files = @(Get-ChildItem $dir -File | Where-Object Name -Match $pattern)
    # Git workspaces such as Rune keep their license at the repository root.
    while (-not $files -and $p.source -like 'git+*' -and -not (Test-Path (Join-Path $dir '.git'))) {
        $dir = Split-Path $dir -Parent
        if (-not $dir) { break }
        $files = @(Get-ChildItem $dir -File | Where-Object Name -Match $pattern)
    }
    $label = "$($p.name) $($p.version) ($($p.license))"
    if (-not $files) { $files = @($null) }
    foreach ($file in $files) {
        $text = $file ? (Get-Content $file.FullName -Raw).Trim() : 'No license file shipped with the crate.'
        if (-not $texts.Contains($text)) { $texts[$text] = [Collections.Generic.List[string]]::new() }
        if (-not $texts[$text].Contains($label)) { $texts[$text].Add($label) }
    }
}

$dist = Join-Path $root 'dist'
$stage = Join-Path $root 'target/package'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $dist, $stage | Out-Null
Copy-Item $exe, (Join-Path $root 'LICENSE') $stage
$notices = foreach ($entry in $texts.GetEnumerator()) {
    ('=' * 80), ($entry.Value -join "`n"), ('-' * 80), $entry.Key, ''
}
Set-Content (Join-Path $stage 'THIRD_PARTY_LICENSES.txt') $notices

$version = $packages[$metadata.resolve.root].version
$zip = Join-Path $dist "rustyslide-$version-windows-x64.zip"
Compress-Archive (Join-Path $stage '*') $zip -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Set-Content "$zip.sha256" "$hash  $(Split-Path $zip -Leaf)"
"$zip"
"$($seen.Count) dependencies, $($texts.Count) distinct license texts"
