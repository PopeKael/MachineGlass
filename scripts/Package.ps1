param(
    [string]$OutputDirectory = 'dist\MachineGlass',
    [switch]$SkipExecutableRefresh,
    [string]$ArchivePath
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $binary = Join-Path $repoRoot 'target\release\MachineGlass.exe'
    if (-not (Test-Path -LiteralPath $binary)) { throw 'Run cargo build --release --locked first.' }
    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
    $destinationBinary = Join-Path $OutputDirectory 'MachineGlass.exe'
    # Documentation and notices can be refreshed while this exact build is running.
    if (-not $SkipExecutableRefresh -and (-not (Test-Path -LiteralPath $destinationBinary) -or
        (Get-FileHash -LiteralPath $binary).Hash -ne (Get-FileHash -LiteralPath $destinationBinary).Hash)) {
        Copy-Item -LiteralPath $binary -Destination $destinationBinary
    }
    Copy-Item -LiteralPath 'README.md' -Destination $OutputDirectory
    Copy-Item -LiteralPath 'LICENSE' -Destination $OutputDirectory
    Copy-Item -LiteralPath 'docs' -Destination $OutputDirectory -Recurse -Force
    $metadataText = & cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Could not inspect locked dependencies.' }
    $metadata = $metadataText | ConvertFrom-Json
    $nodes = @{}
    foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }
    $seen = [System.Collections.Generic.HashSet[string]]::new()
    $queue = [System.Collections.Generic.Queue[string]]::new()
    $queue.Enqueue($metadata.resolve.root)
    while ($queue.Count -gt 0) {
        $packageId = $queue.Dequeue()
        if ($seen.Add($packageId)) {
            foreach ($dep in $nodes[$packageId].dependencies) { $queue.Enqueue($dep) }
        }
    }
    $noticeRoot = Join-Path $OutputDirectory 'third-party'
    New-Item -ItemType Directory -Force -Path $noticeRoot | Out-Null
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add('# Third-party source licence inventory')
    $lines.Add('Generated from Cargo.lock for the Windows dependency graph. Includes build-time dependencies.')
    foreach ($package in ($metadata.packages | Sort-Object name, version)) {
        if (-not $seen.Contains($package.id) -or $package.name -eq 'machineglass') { continue }
        $lines.Add("`n## $($package.name) $($package.version)`n$($package.license)`n$($package.repository)")
        $sourceDir = Split-Path -Parent $package.manifest_path
        $texts = Get-ChildItem -LiteralPath $sourceDir -File -Recurse | Where-Object {
            $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE|OFL|UFL|FONTLOG)([-._].*)?$'
        }
        $destination = Join-Path $noticeRoot "$($package.name)-$($package.version)"
        if ($texts.Count -gt 0) {
            foreach ($file in $texts) {
                $relativePath = $file.FullName.Substring($sourceDir.Length + 1)
                $targetFile = Join-Path $destination $relativePath
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $targetFile) | Out-Null
                Copy-Item -LiteralPath $file.FullName -Destination $targetFile
            }
        } else {
            $fallbackGroup = switch -Regex ($package.name) {
                '^(ecolor|eframe|egui|egui_glow|egui-winit|emath|epaint)$' { 'egui'; break }
                '^clipboard-win$' { 'clipboard-win'; break }
                '^(gl_generator|khronos_api)$' { 'gl-rs'; break }
                '^profiling$' { 'profiling'; break }
                default { $null }
            }
            if (-not $fallbackGroup) { throw "Missing licence notice for $($package.name) $($package.version)." }
            $fallback = Join-Path 'assets\third-party-notices' $fallbackGroup
            New-Item -ItemType Directory -Force -Path $destination | Out-Null
            Copy-Item -Path (Join-Path $fallback 'LICENSE*') -Destination $destination
            Copy-Item -LiteralPath 'assets\third-party-notices\sources.json' -Destination $destination
            $lines.Add('Licence texts supplied from the upstream commit recorded in the crate source; see sources.json.')
        }
    }
    $lines | Set-Content -LiteralPath (Join-Path $OutputDirectory 'THIRD-PARTY-NOTICES.md') -Encoding UTF8
    if ($ArchivePath) {
        Add-Type -AssemblyName System.IO.Compression
        $archiveFile = [System.IO.File]::Open($ArchivePath, [System.IO.FileMode]::Create)
        try {
            $archive = [System.IO.Compression.ZipArchive]::new($archiveFile, [System.IO.Compression.ZipArchiveMode]::Create, $true)
            try {
                $root = (Resolve-Path -LiteralPath $OutputDirectory).Path
                foreach ($file in Get-ChildItem -LiteralPath $root -File -Recurse) {
                    $relative = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
                    $source = if ($relative -eq 'MachineGlass.exe') { $binary } else { $file.FullName }
                    $entry = $archive.CreateEntry("MachineGlass/$relative", [System.IO.Compression.CompressionLevel]::Optimal)
                    $inputStream = [System.IO.File]::OpenRead($source)
                    $outputStream = $entry.Open()
                    try { $inputStream.CopyTo($outputStream) } finally { $outputStream.Dispose(); $inputStream.Dispose() }
                }
            } finally { $archive.Dispose() }
        } finally { $archiveFile.Dispose() }
        $hash = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $([System.IO.Path]::GetFileName($ArchivePath))" | Set-Content -LiteralPath "$ArchivePath.sha256" -Encoding ascii
    }
    Get-FileHash -LiteralPath $binary -Algorithm SHA256
} finally { Pop-Location }
