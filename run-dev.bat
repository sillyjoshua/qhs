@echo off
setlocal
cd /d "%~dp0"

REM Runs QHS from source (embedded web assets, debug build).
cargo run --manifest-path "src-tauri\Cargo.toml"

if errorlevel 1 (
  echo.
  echo Build failed. Make sure Rust and the MSVC Build Tools are installed.
  pause
)
