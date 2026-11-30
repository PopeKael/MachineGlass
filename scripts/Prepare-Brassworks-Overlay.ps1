$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$repoRoot = Split-Path -Parent $PSScriptRoot
$skinRoot = Join-Path $repoRoot 'assets\skins'
$sourcePath = Join-Path $skinRoot 'brassworks-reference.png'
$outputPath = Join-Path $skinRoot 'brassworks-overlay.png'
$source = [System.Drawing.Image]::FromFile($sourcePath)
$bitmap = [System.Drawing.Bitmap]::new(
    $source.Width,
    $source.Height,
    [System.Drawing.Imaging.PixelFormat]::Format32bppArgb
)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.DrawImage($source, 0, 0, $source.Width, $source.Height)
$source.Dispose()
$graphics.Dispose()

function Clear-Rect([int]$Left, [int]$Top, [int]$Right, [int]$Bottom) {
    $transparent = [System.Drawing.Color]::FromArgb(0, 0, 0, 0)
    for ($y = $Top; $y -lt $Bottom; $y++) {
        for ($x = $Left; $x -lt $Right; $x++) {
            $bitmap.SetPixel($x, $y, $transparent)
        }
    }
}

function Clear-Ellipse([int]$CenterX, [int]$CenterY, [int]$RadiusX, [int]$RadiusY) {
    $transparent = [System.Drawing.Color]::FromArgb(0, 0, 0, 0)
    for ($y = $CenterY - $RadiusY; $y -le $CenterY + $RadiusY; $y++) {
        for ($x = $CenterX - $RadiusX; $x -le $CenterX + $RadiusX; $x++) {
            $dx = ($x - $CenterX) / [double]$RadiusX
            $dy = ($y - $CenterY) / [double]$RadiusY
            if (($dx * $dx) + ($dy * $dy) -le 1.0) {
                $bitmap.SetPixel($x, $y, $transparent)
            }
        }
    }
}

# Geometry is in source-image pixels (2170 × 725). Keep the original brass
# bezels and plaques; clear only the content areas where the app paints live data.
$moduleCenters = @(204, 501, 798, 1096, 1393, 1690, 1987)
foreach ($centerX in $moduleCenters) {
    Clear-Ellipse -CenterX $centerX -CenterY 257 -RadiusX 112 -RadiusY 81
    Clear-Rect -Left ($centerX - 116) -Top 257 -Right ($centerX + 116) -Bottom 338
    Clear-Rect -Left ($centerX - 126) -Top 406 -Right ($centerX + 126) -Bottom 610
}

# Live navigation selector, read-only badge, and dynamic status plaque.
Clear-Rect -Left 461 -Top 77 -Right 786 -Bottom 124
Clear-Rect -Left 1797 -Top 76 -Right 2124 -Bottom 126
Clear-Rect -Left 63 -Top 657 -Right 1083 -Bottom 700

$bitmap.Save($outputPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bitmap.Dispose()
Get-FileHash -LiteralPath $outputPath -Algorithm SHA256
