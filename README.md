# QHS - Quick Host Server

A lightweight Windows desktop app that serves a local folder over the internet
through a **Cloudflare Quick Tunnel**. Pick a folder, press **Start Hosting**,
share the `https://*.trycloudflare.com` link.

Built with **Rust + Tauri v2** and a plain HTML/CSS/JS frontend (no Node.js or
npm required).

## Features

- Native folder picker, custom local port, optional PIN protection
- Read-only HTTP server bound to `127.0.0.1` only
- Clean, responsive directory listing (served on phones too)
- HTTP Range requests for large files and video playback
- Live status, clickable public link, **Copy Link**
- Activity log with cloudflared output and request lines
- Clear **cloudflared.exe not found** banner with setup instructions
- `cloudflared` is killed with its whole process tree on Stop / app close

## Requirements

- Windows 10/11 (WebView2 runtime is preinstalled on current Windows)
- Rust 1.77+ with the MSVC toolchain (default `rustup` setup)
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
  with **Desktop development with C++** (provides `link.exe`)
- `cloudflared.exe` - see below

No Node.js, no Python, no runtime dependencies for the app itself.

## Get cloudflared

Option A - automatic:

```powershell
powershell -ExecutionPolicy Bypass -File tools\get_cloudflared.ps1
```

Option B - manual: download the Windows binary from
<https://github.com/cloudflare/cloudflared/releases/latest> and place it at
`bin\cloudflared.exe`.

QHS searches `bin\cloudflared.exe` (next to the app / repo), then `cloudflared`
on `PATH`, then the `QHS_CLOUDFLARED` environment variable.

## Run

```bat
run-dev.bat
```

or:

```bat
cargo run --manifest-path src-tauri\Cargo.toml
```

For the full Tauri dev experience (watch + rebuild on changes):

```powershell
cargo install tauri-cli --version "^2" --locked
cargo tauri dev --manifest-path src-tauri\Cargo.toml
```

## Build a release

```powershell
cargo build --release --manifest-path src-tauri\Cargo.toml
```

The executable is at `src-tauri\target\release\qhs.exe`.

For installers (MSI/NSIS), install the Tauri CLI and run:

```powershell
cargo tauri build --manifest-path src-tauri\Cargo.toml
```

The installer includes `cloudflared.exe` under `bin\` and
`WebView2Loader.dll` next to `qhs.exe`, so QHS works out of the box - including
builds made with the GNU toolchain, which link the WebView2 loader
dynamically. If you build without those files, copy `cloudflared.exe` into
`bin` next to the installed executable (or add it to `PATH`) and place
`WebView2Loader.dll` next to `qhs.exe`.

## Project layout

```
bin/                     cloudflared.exe goes here (or use PATH)
src-tauri/
  Cargo.toml
  tauri.conf.json        window, CSP, bundle settings
  capabilities/          Tauri v2 permissions (core only)
  icons/                 generated app icon set
  resources/             WebView2Loader.dll (bundled next to the exe)
  src/
    main.rs              thin entry point
    lib.rs               Tauri commands, state, exit cleanup
    server/              (server.rs) axum + tower-http file server
    tunnel.rs            cloudflared process manager
web/                     index.html, styles.css, main.js
tools/
  get_cloudflared.ps1    downloads the latest cloudflared.exe
  make_icons.ps1         regenerates the icon set
run-dev.bat
```

## How it works

1. `start_hosting` validates inputs, finds cloudflared, and starts an
   `axum` HTTP server on `127.0.0.1:<port>`.
2. The server serves the picked folder:
   - only `GET`/`HEAD`; every other method returns `405`
   - optional PIN via HTTP Basic auth (PIN is the password, any username)
   - `..`, encoded/backslash traversal, drive letters, Windows reserved names
     and symlinks escaping the root are rejected (`403`)
   - real files are served by `tower-http::ServeDir` (MIME, HEAD, Range)
   - directory requests without `index.html` get a styled listing
3. `cloudflared tunnel --no-autoupdate --url http://127.0.0.1:<port>` is spawned
   without a console window. Its output is parsed for the public URL and
   streamed to the UI as `qhs:*` events.
4. **Stop Hosting** terminates the tunnel via `taskkill /T /F`, then stops the
   local server. `RunEvent::ExitRequested` and `RunEvent::Exit` run the same
   cleanup, so no zombie `cloudflared.exe` remains after closing the window.

### Tauri commands

| Command | Purpose |
| --- | --- |
| `pick_folder` | native folder picker (rfd) |
| `start_hosting` | start HTTP server + cloudflared |
| `stop_hosting` | kill both children |
| `check_cloudflared` | resolve cloudflared path (for the missing banner) |
| `open_bin_folder` | open the `bin` folder in Explorer |
| `open_url` | open the public link in the default browser |

### Events

`qhs:log`, `qhs:url`, `qhs:tunnel-exit`, `qhs:host-error`, `qhs:stopped`.

## Security notes

- Quick Tunnel URLs are **public** and temporary. Anyone with the link can read
  the shared folder unless a PIN is enabled.
- The PIN uses HTTP Basic auth over the Cloudflare HTTPS link. It is not
  rate-limited or account-managed - use a long, random PIN for sensitive data.
- The server never exposes the machine directly: it listens on loopback only.
- Hidden dotfiles are omitted from listings (they are still reachable if you
  know the exact URL, subject to the same path checks). Do not share folders
  containing secrets.
- There is no upload, delete, or write path anywhere in the server.

## Tests

```powershell
cargo test --manifest-path src-tauri\Cargo.toml
```

Covered: directory listing, file + Range + HEAD responses, 404s, redirects,
traversal blocking, read-only enforcement, PIN auth, and cloudflared URL parsing.

## Troubleshooting

- **"cloudflared.exe not found"** - use `tools\get_cloudflared.ps1`, place the
  exe in `bin`, or add it to `PATH`. Then click **Re-check**.
- **Port already in use** - choose another port (8080, 8081, 3000...).
- **Link takes a few seconds** - cloudflared must connect to Cloudflare; the app
  waits up to 60 seconds and reports a timeout in the Activity log.
- **Corporate VPN/proxy** - Quick Tunnels need outbound HTTPS; restrictive
  networks may block them.
- **Antivirus flags cloudflared** - it is Cloudflare's official binary; verify
  the download against the official release page.
