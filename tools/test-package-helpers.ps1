#requires -Version 7
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'package-helpers.ps1')

$expected = Join-Path 'C:/build/custom' 'x86_64-pc-windows-msvc/release/rustyslide.exe'
$actual = Get-ReleaseExecutable @{ target_directory = 'C:/build/custom' } 'x86_64-pc-windows-msvc'
if ($actual -ne $expected) { throw 'Cargo target directory was not used' }

$path = 'C:\Users\Tëster\project'
$differentCase = 'c:\users\TËSTER\PROJECT'
foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode, [Text.Encoding]::Latin1)) {
    $bytes = $encoding.GetBytes($differentCase)
    if (-not (Test-LocalPathLeak $bytes @($path))) { throw "Path not detected in $($encoding.WebName)" }
}
$unaligned = [byte[]] (@(0xff) + [Text.Encoding]::Unicode.GetBytes($differentCase))
if (-not (Test-LocalPathLeak $unaligned @($path))) { throw 'Unaligned UTF-16 path not detected' }
if (Test-LocalPathLeak ([Text.Encoding]::UTF8.GetBytes('not a local path')) @($path)) { throw 'Unexpected path match' }
'Package helper checks passed'
