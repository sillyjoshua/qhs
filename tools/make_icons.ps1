# Generates the QHS icon set (PNG + ICO) with no external tools.
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$outDir = Join-Path $PSScriptRoot "..\src-tauri\icons"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$outDir = (Resolve-Path $outDir).Path

function New-LogoBitmap([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap($size, $size)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

    $rect = New-Object System.Drawing.Rectangle(0, 0, $size, $size)
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        $rect,
        [System.Drawing.Color]::FromArgb(37, 99, 235),
        [System.Drawing.Color]::FromArgb(30, 64, 175),
        45.0)

    $radius = [int]($size * 0.22)
    $d = $radius * 2
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc(0, 0, $d, $d, 180, 90)
    $path.AddArc($size - $d, 0, $d, $d, 270, 90)
    $path.AddArc($size - $d, $size - $d, $d, $d, 0, 90)
    $path.AddArc(0, $size - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $g.FillPath($brush, $path)

    $fontSize = [float]($size * 0.60)
    $font = New-Object System.Drawing.Font(
        "Segoe UI", $fontSize,
        [System.Drawing.FontStyle]::Bold,
        [System.Drawing.GraphicsUnit]::Pixel)
    $format = New-Object System.Drawing.StringFormat
    $format.Alignment = [System.Drawing.StringAlignment]::Center
    $format.LineAlignment = [System.Drawing.StringAlignment]::Center
    $white = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::White)
    $textRect = New-Object System.Drawing.RectangleF(
        0, [float]($size * -0.02), [float]$size, [float]$size)
    $g.DrawString("Q", $font, $white, $textRect, $format)

    # Small upload arrow in the lower-right corner.
    $penWidth = [float]($size * 0.045)
    $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::White, $penWidth)
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $cx = [float]($size * 0.74)
    $cy = [float]($size * 0.76)
    $arm = [float]($size * 0.09)
    $g.DrawLine($pen, $cx, ($cy + $arm), $cx, ($cy - $arm))
    $g.DrawLine($pen, ($cx - $arm), ($cy - $arm * 0.15), $cx, ($cy - $arm))
    $g.DrawLine($pen, ($cx + $arm), ($cy - $arm * 0.15), $cx, ($cy - $arm))
    $g.DrawLine($pen, ($cx - $arm), ($cy + $arm * 0.9), ($cx + $arm), ($cy + $arm * 0.9))

    $g.Dispose()
    return $bmp
}

function Save-Scaled($source, [int]$size, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap($size, $size)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.DrawImage($source, 0, 0, $size, $size)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose()
    $bmp.Dispose()
}

$base = New-LogoBitmap 256
Save-Scaled $base 32 (Join-Path $outDir "32x32.png")
Save-Scaled $base 128 (Join-Path $outDir "128x128.png")
Save-Scaled $base 256 (Join-Path $outDir "128x128@2x.png")
Save-Scaled $base 256 (Join-Path $outDir "icon.png")

# Build a multi-size PNG-compressed ICO.
$sizes = @(16, 32, 48, 64, 128, 256)
$blobs = @{}
$temp = Join-Path $env:TEMP ("qhs-ico-" + [Guid]::NewGuid().ToString("N") + ".png")
foreach ($s in $sizes) {
    Save-Scaled $base $s $temp
    $blobs[$s] = [System.IO.File]::ReadAllBytes($temp)
}
Remove-Item $temp -Force
$base.Dispose()

$icoPath = Join-Path $outDir "icon.ico"
$stream = [System.IO.File]::Create($icoPath)
$writer = New-Object System.IO.BinaryWriter($stream)
$writer.Write([UInt16]0)
$writer.Write([UInt16]1)
$writer.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
foreach ($s in $sizes) {
    $dim = if ($s -ge 256) { 0 } else { $s }
    $data = $blobs[$s]
    $writer.Write([Byte]$dim)
    $writer.Write([Byte]$dim)
    $writer.Write([Byte]0)
    $writer.Write([Byte]0)
    $writer.Write([UInt16]1)
    $writer.Write([UInt16]32)
    $writer.Write([UInt32]$data.Length)
    $writer.Write([UInt32]$offset)
    $offset += $data.Length
}
foreach ($s in $sizes) {
    $writer.Write($blobs[$s])
}
$writer.Close()

Write-Host "Icons written to $outDir"
