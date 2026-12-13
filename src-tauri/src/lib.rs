mod server;
mod tunnel;

use std::{
    path::PathBuf,
    sync::Mutex,
};

use tauri::{Emitter, Manager, State};

#[derive(Default)]
struct AppState {
    server: Mutex<Option<server::LocalServer>>,
    tunnel: Mutex<Option<tunnel::Tunnel>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StartInfo {
    port: u16,
    local_url: String,
}

/// Kill both children. Safe to call repeatedly and from the exit handler.
fn stop_everything(state: &AppState) {
    let tunnel = state.tunnel.lock().unwrap().take();
    if let Some(tunnel) = tunnel {
        tunnel.stop();
    }
    let server = state.server.lock().unwrap().take();
    if let Some(server) = server {
        server.stop();
    }
}

#[tauri::command]
async fn pick_folder() -> Option<String> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Choose a folder to share")
            .pick_folder()
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
async fn start_hosting(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    folder: String,
    port: u16,
    pin: Option<String>,
) -> Result<StartInfo, String> {
    let folder = folder.trim().to_string();
    if folder.is_empty() {
        return Err("Choose a folder to share first.".into());
    }
    let path = PathBuf::from(&folder);
    if !path.is_dir() {
        return Err(format!("That folder does not exist:\n{folder}"));
    }
    if !(1..=65535).contains(&port) {
        return Err("Choose a port between 1 and 65535.".into());
    }

    let pin = pin
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = &pin {
        if value.chars().count() < 4 {
            return Err("The PIN must be at least 4 characters long.".into());
        }
    }

    let executable = tunnel::find_cloudflared().ok_or_else(tunnel::missing_message)?;

    stop_everything(&state);

    let local = server::start(path, port, pin, app.clone()).await?;
    let actual_port = local.port;

    let cloudflared = match tunnel::start(&executable, actual_port, app.clone()) {
        Ok(tunnel) => tunnel,
        Err(err) => {
            local.stop();
            return Err(err);
        }
    };

    *state.server.lock().unwrap() = Some(local);
    *state.tunnel.lock().unwrap() = Some(cloudflared);

    let local_url = format!("http://127.0.0.1:{actual_port}");
    let _ = app.emit("qhs:log", format!("Sharing {folder} at {local_url}"));

    Ok(StartInfo {
        port: actual_port,
        local_url,
    })
}

#[tauri::command]
async fn stop_hosting(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    stop_everything(&state);
    let _ = app.emit("qhs:stopped", ());
    Ok(())
}

#[tauri::command]
fn check_cloudflared() -> Option<String> {
    tunnel::find_cloudflared().map(|path| path.display().to_string())
}

#[tauri::command]
fn open_bin_folder() -> Result<String, String> {
    let dir = tunnel::preferred_bin_dir();
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(&dir)
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    Ok(dir.display().to_string())
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http(s) links can be opened.".into());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url.as_str()])
            .spawn()
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            start_hosting,
            stop_hosting,
            check_cloudflared,
            open_bin_folder,
            open_url
        ])
        .build(tauri::generate_context!())
        .expect("failed to build QHS")
        .run(|app, event| {
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                stop_everything(&app.state::<AppState>());
            }
        });
}
