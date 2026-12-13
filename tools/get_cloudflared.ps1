# Downloads the latest cloudflared.exe for Windows into <repo>\bin.
$ErrorActionPreference = "Stop"

$binDir = Join-Path $PSScriptRoot "..\bin"
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
$binDir = (Resolve-Path $binDir).Path

$arch = if ([Environment]::Is64BitOperatingSystem) { "amd64" } else { "386" }
$url = "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-$arch.exe"
$destination = Join-Path $binDir "cloudflared.exe"

Write-Host "Downloading cloudflared ($arch)..."
Write-Host "  $url"
Invoke-WebRequest -Uri $url -OutFile $destination -UseBasicParsing

$size = [math]::Round((Get-Item $destination).Length / 1MB, 1)
Write-Host "Saved to $destination ($size MB)"
Write-Host "Start QHS and click Re-check."
