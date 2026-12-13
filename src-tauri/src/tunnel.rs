//! cloudflared child-process manager.
//!
//! Spawns `cloudflared tunnel --no-autoupdate --url http://127.0.0.1:PORT`,
//! watches stderr for the public `https://*.trycloudflare.com` URL, forwards
//! output to the UI, and guarantees the whole process tree is killed.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use regex::Regex;
use tauri::{AppHandle, Emitter};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Tunnel {
    child: Arc<Mutex<Child>>,
    pid: u32,
    stop_flag: Arc<AtomicBool>,
    url: Arc<Mutex<Option<String>>>,
    reader: Option<JoinHandle<()>>,
    watchdog: Option<JoinHandle<()>>,
}

pub fn extract_url(line: &str) -> Option<String> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let regex = URL_RE.get_or_init(|| {
        Regex::new(r"https://[A-Za-z0-9][A-Za-z0-9-]*\.trycloudflare\.com").unwrap()
    });
    regex.find(line).map(|found| found.as_str().to_string())
}

/// Remove ANSI escape sequences (cloudflared colorizes its logs on a TTY).
fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&next) = chars.peek() {
                    chars.next();
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        output.push(character);
    }
    output
}

fn bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            // Installed layout: <install dir>/bin/cloudflared.exe
            dirs.push(exe_dir.join("bin"));
            // Dev layout: <repo>/src-tauri/target/debug/qhs.exe
            if let Some(repo) = exe_dir
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
            {
                dirs.push(repo.join("bin"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("bin"));
    }
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("bin"));
    dirs
}

pub fn preferred_bin_dir() -> PathBuf {
    let dirs = bin_dirs();
    if let Some(existing) = dirs.iter().find(|dir| dir.is_dir()) {
        return existing.clone();
    }
    dirs.first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("bin"))
}

pub fn find_cloudflared() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("QHS_CLOUDFLARED").map(PathBuf::from) {
        if configured.is_file() {
            return Some(configured);
        }
    }

    for dir in bin_dirs() {
        for name in ["cloudflared.exe", "cloudflared"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in ["cloudflared.exe", "cloudflared"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn missing_message() -> String {
    format!(
        "cloudflared.exe was not found.\n\n\
         Place cloudflared.exe in:\n{}\n\n\
         or install cloudflared and add it to PATH.\n\n\
         Download: https://github.com/cloudflare/cloudflared/releases/latest",
        preferred_bin_dir().display()
    )
}

pub fn start(exe: &Path, port: u16, app: AppHandle) -> Result<Tunnel, String> {
    let mut command = Command::new(exe);
    command
        .arg("tunnel")
        .arg("--no-autoupdate")
        .arg("--url")
        .arg(format!("http://127.0.0.1:{port}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|err| format!("Could not start cloudflared: {err}"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Could not read cloudflared output.".to_string())?;
    let pid = child.id();
    let child = Arc::new(Mutex::new(child));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let reader = {
        let app = app.clone();
        let child = child.clone();
        let stop_flag = stop_flag.clone();
        let url = url.clone();
        thread::Builder::new()
            .name("qhs-cloudflared".into())
            .spawn(move || {
                let lines = BufReader::new(stderr);
                for line in lines.lines() {
                    let Ok(line) = line else { break };
                    let clean = strip_ansi(&line);
                    let clean = clean.trim();
                    if clean.is_empty() {
                        continue;
                    }
                    let _ = app.emit("qhs:log", format!("cloudflared: {clean}"));

                    let mut slot = url.lock().unwrap();
                    if slot.is_none() {
                        if let Some(found) = extract_url(clean) {
                            *slot = Some(found.clone());
                            drop(slot);
                            let _ = app.emit("qhs:url", found);
                        }
                    }
                }

                let code = child
                    .lock()
                    .ok()
                    .and_then(|mut child| child.try_wait().ok().flatten())
                    .and_then(|status| status.code());
                if !stop_flag.load(Ordering::SeqCst) {
                    let _ = app.emit("qhs:tunnel-exit", code.unwrap_or(-1));
                }
            })
            .map_err(|err| format!("Could not start cloudflared reader: {err}"))?
    };

    let watchdog = {
        let app = app.clone();
        let stop_flag = stop_flag.clone();
        let url = url.clone();
        thread::Builder::new()
            .name("qhs-tunnel-watchdog".into())
            .spawn(move || {
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(60) {
                    if stop_flag.load(Ordering::SeqCst) {
                        return;
                    }
                    if url.lock().map(|slot| slot.is_some()).unwrap_or(false) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(300));
                }
                if stop_flag.load(Ordering::SeqCst) {
                    return;
                }
                if url.lock().map(|slot| slot.is_none()).unwrap_or(false) {
                    let _ = app.emit(
                        "qhs:host-error",
                        "cloudflared did not produce a public link within 60 seconds. \
                         Check your internet connection, VPN or firewall and try again.",
                    );
                }
            })
            .ok()
    };

    Ok(Tunnel {
        child,
        pid,
        stop_flag,
        url,
        reader: Some(reader),
        watchdog,
    })
}

impl Tunnel {
    /// Kill cloudflared and its helpers, then wait for the reader to finish.
    pub fn stop(mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        kill_process_tree(self.pid);

        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(watchdog) = self.watchdog.take() {
            let _ = watchdog.join();
        }
        let _ = self.url.lock().map(|mut slot| slot.take());
    }
}

#[cfg(windows)]
fn kill_process_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let pid = pid.to_string();
    let _ = Command::new("taskkill")
        .args(["/PID", pid.as_str(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn kill_process_tree(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_public_url_from_log_line() {
        let line = "2026-01-01T00:00:00Z INF |  https://brave-blue-otter.trycloudflare.com  |";
        assert_eq!(
            extract_url(line).as_deref(),
            Some("https://brave-blue-otter.trycloudflare.com")
        );
        assert_eq!(extract_url("no url here"), None);
        assert_eq!(
            extract_url("https://example.com").as_deref(),
            None
        );
    }

    #[test]
    fn strips_ansi_sequences() {
        assert_eq!(strip_ansi("\x1b[32mINF\x1b[0m ready"), "INF ready");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn finds_or_reports_cloudflared() {
        // Either a real binary is available or the error message is actionable.
        match find_cloudflared() {
            Some(path) => assert!(path.is_file()),
            None => assert!(missing_message().contains("cloudflared.exe")),
        }
    }
}
