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

$global:packageTestFixtures = @(
    @{ id = 'root'; name = 'rustyslide'; version = '0.1.0'; license = 'MIT'; text = $null },
    @{ id = 'runtime'; name = 'runtime-crate'; version = '1.0.0'; license = 'MIT'; text = 'RUNTIME LICENSE' },
    @{ id = 'dev'; name = 'dev-crate'; version = '1.0.0'; license = 'MIT'; text = 'DEV LICENSE' },
    @{ id = 'macro'; name = 'macro-crate'; version = '1.0.0'; license = 'MIT'; text = 'MACRO LICENSE' },
    @{ id = 'build'; name = 'build-crate'; version = '1.0.0'; license = 'MIT'; text = 'BUILD LICENSE' }
)
foreach ($fixture in $global:packageTestFixtures) {
    $dir = if ($fixture.id -eq 'root') { $packageTestRoot } else { Join-Path $packageTestRoot $fixture.id }
    New-Item -ItemType Directory -Force $dir | Out-Null
    if ($fixture.text) { Set-Content (Join-Path $dir 'LICENSE') $fixture.text }
}

function global:cargo {
    if ($args[0] -eq 'metadata') {
        $packages = @($global:packageTestFixtures | ForEach-Object {
            $dir = if ($_.id -eq 'root') { $global:packageTestRoot } else { Join-Path $global:packageTestRoot $_.id }
            @{
                id = $_.id
                name = $_.name
                version = $_.version
                license = $_.license
                manifest_path = (Join-Path $dir 'Cargo.toml')
                source = $null
            }
        })
        $normal = @(@{ kind = $null })
        $nodes = @(
            @{ id = 'root'; deps = @(
                @{ pkg = 'runtime'; dep_kinds = $normal },
                @{ pkg = 'dev'; dep_kinds = @(@{ kind = 'dev' }, @{ kind = $null }) },
                @{ pkg = 'macro'; dep_kinds = $normal },
                @{ pkg = 'build'; dep_kinds = @(@{ kind = 'build' }) }
            ) },
            @{ id = 'runtime'; deps = @() },
            @{ id = 'dev'; deps = @() },
            @{ id = 'macro'; deps = @() },
            @{ id = 'build'; deps = @() }
        )
        @{
            target_directory = $global:packageTestTarget
            packages = $packages
            resolve = @{ root = 'root'; nodes = $nodes }
        } | ConvertTo-Json -Depth 10 -Compress
    } elseif ($args[0] -eq 'tree') {
        if ($args -notcontains 'normal,no-proc-macro') {
            throw "Unexpected cargo tree edges: $($args -join ' ')"
        }
        @(
            "rustyslide v0.1.0 ($global:packageTestRoot)",
            'runtime-crate v1.0.0',
            'runtime-crate v1.0.0 (*)',
            '[dev-dependencies]'
        )
    } elseif ($args[0] -eq 'build') {
        $exe = Join-Path $global:packageTestTarget 'x86_64-pc-windows-msvc/release/rustyslide.exe'
        New-Item -ItemType Directory -Force (Split-Path $exe) | Out-Null
        [IO.File]::WriteAllText($exe, 'FRESH')
    } else { throw 'Unexpected cargo command' }
}

function Read-ZipText($archive, $name) {
    $entry = $archive.GetEntry($name)
    if (-not $entry) { throw "$name missing from archive" }
    $reader = [IO.StreamReader]::new($entry.Open())
    try { return $reader.ReadToEnd() } finally { $reader.Dispose() }
}

try {
    $output = @(& (Join-Path $packageTestRoot 'tools/package.ps1'))
    if ($output[-1] -ne '1 dependencies, 1 distinct license texts') {
        throw "Unexpected package summary: $($output[-1])"
    }
    $zip = Join-Path $packageTestRoot 'dist/rustyslide-0.1.0-windows-x64.zip'
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if ((Read-ZipText $archive 'rustyslide.exe') -ne 'FRESH') {
            throw 'Archive contains a stale executable'
        }
        $notices = Read-ZipText $archive 'THIRD_PARTY_LICENSES.txt'
        if (-not $notices.Contains('runtime-crate 1.0.0 (MIT)') -or
            -not $notices.Contains('RUNTIME LICENSE')) {
            throw 'Runtime dependency license missing from archive'
        }
        foreach ($excluded in @('dev-crate', 'macro-crate', 'build-crate', 'DEV LICENSE', 'MACRO LICENSE', 'BUILD LICENSE')) {
            if ($notices.Contains($excluded)) {
                throw "Notice file contains excluded content: $excluded"
            }
        }
    } finally { $archive.Dispose() }
    'Package script used the configured Cargo output and release-only licenses'
} finally {
    Set-Location $repo
    Remove-Item function:global:cargo -ErrorAction SilentlyContinue
    Remove-Variable -Name packageTestFixtures -Scope Global -ErrorAction SilentlyContinue
    $resolved = [IO.Path]::GetFullPath($packageTestRoot)
    if (-not $resolved.StartsWith($testBase + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Refusing to remove a test directory outside the package test root'
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
