#requires -Version 7
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$testBase = [IO.Path]::GetFullPath((Join-Path $repo 'target/package-tests'))
New-Item -ItemType Directory -Force $testBase | Out-Null
$global:packageTestRoot = Join-Path $testBase ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Force (Join-Path $packageTestRoot 'tools') | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'package.ps1'), (Join-Path $PSScriptRoot 'package-helpers.ps1') (Join-Path $packageTestRoot 'tools')
Copy-Item (Join-Path $repo 'LICENSE') $packageTestRoot
$target = 'x86_64-pc-windows-msvc'
$global:packageTestTarget = Join-Path $packageTestRoot 'custom-target'
$stale = Join-Path $packageTestRoot "target/$target/release/rustyslide.exe"
New-Item -ItemType Directory -Force (Split-Path $stale) | Out-Null
[IO.File]::WriteAllText($stale, 'STALE')

function global:cargo {
    if ($args[0] -eq 'metadata') {
        @{
            target_directory = $global:packageTestTarget
            packages = @(@{ id = 'root'; name = 'rustyslide'; version = '0.1.0'; manifest_path = (Join-Path $global:packageTestRoot 'Cargo.toml') })
            resolve = @{ root = 'root'; nodes = @(@{ id = 'root'; deps = @() }) }
        } | ConvertTo-Json -Depth 10 -Compress
    } elseif ($args[0] -eq 'build') {
        $exe = Join-Path $global:packageTestTarget 'x86_64-pc-windows-msvc/release/rustyslide.exe'
        New-Item -ItemType Directory -Force (Split-Path $exe) | Out-Null
        [IO.File]::WriteAllText($exe, 'FRESH')
    } else { throw 'Unexpected cargo command' }
}

try {
    & (Join-Path $packageTestRoot 'tools/package.ps1') | Out-Null
    $zip = Join-Path $packageTestRoot 'dist/rustyslide-0.1.0-windows-x64.zip'
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $archive.GetEntry('rustyslide.exe')
        if (-not $entry) { throw 'Release executable missing from archive' }
        $reader = [IO.StreamReader]::new($entry.Open())
        try { $contents = $reader.ReadToEnd() } finally { $reader.Dispose() }
        if ($contents -ne 'FRESH') { throw 'Archive contains a stale executable' }
    } finally { $archive.Dispose() }
    'Package script used the configured Cargo output'
} finally {
    Set-Location $repo
    Remove-Item function:global:cargo -ErrorAction SilentlyContinue
    $resolved = [IO.Path]::GetFullPath($packageTestRoot)
    if (-not $resolved.StartsWith($testBase + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Refusing to remove a test directory outside the package test root'
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
