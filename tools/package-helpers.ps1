#requires -Version 7

function Get-ReleaseExecutable($metadata, [string] $target) {
    Join-Path $metadata.target_directory "$target/release/rustyslide.exe"
}

function Test-LocalPathLeak([byte[]] $bytes, [string[]] $needles) {
    $views = @(
        [Text.Encoding]::Latin1.GetString($bytes)
        [Text.Encoding]::UTF8.GetString($bytes)
        [Text.Encoding]::Unicode.GetString($bytes)
    )
    if ($bytes.Length -gt 1) {
        $views += [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
    }
    foreach ($needle in $needles) {
        if (-not $needle) { continue }
        foreach ($view in $views) {
            if ($view.Contains($needle, [StringComparison]::OrdinalIgnoreCase)) {
                return $true
            }
        }
    }
    return $false
}
