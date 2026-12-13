QHS looks for cloudflared in this order:

  1. bin\cloudflared.exe  (this folder)
  2. cloudflared.exe on PATH
  3. The QHS_CLOUDFLARED environment variable (full path to the exe)

Place cloudflared.exe here:

  https://github.com/cloudflare/cloudflared/releases/latest

Or run  tools\get_cloudflared.ps1  from the project root to download it
automatically.
