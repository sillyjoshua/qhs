//! QHS local read-only HTTP file server.
//!
//! Bound to 127.0.0.1 only. GET/HEAD only, optional PIN (HTTP Basic auth),
//! strict path containment, clean directory listings. Range requests and
//! MIME handling for real files are delegated to `tower-http::ServeDir`.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, Response, StatusCode},
    Router,
};
use base64::Engine as _;
use chrono::{DateTime, Local};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use tokio::net::TcpListener;
use tower::ServiceExt;
use tower_http::services::ServeDir;

const URL_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(b'!');

pub struct ServerCtx {
    root: PathBuf,
    pin: Option<String>,
    files: ServeDir,
    app: Option<tauri::AppHandle>,
}

impl ServerCtx {
    fn log(&self, message: impl AsRef<str>) {
        if let Some(app) = &self.app {
            use tauri::Emitter;
            let line = format!(
                "[{}] {}",
                Local::now().format("%H:%M:%S"),
                message.as_ref()
            );
            let _ = app.emit("qhs:log", line);
        }
    }
}

pub struct LocalServer {
    task: tauri::async_runtime::JoinHandle<()>,
    pub port: u16,
}

impl LocalServer {
    /// Stop accepting connections and release the port immediately.
    pub fn stop(self) {
        self.task.abort();
    }
}

pub async fn start(
    root: PathBuf,
    port: u16,
    pin: Option<String>,
    app: tauri::AppHandle,
) -> Result<LocalServer, String> {
    spawn(root, port, pin, Some(app)).await
}

#[cfg(test)]
pub(crate) async fn start_for_tests(
    root: PathBuf,
    pin: Option<String>,
) -> Result<LocalServer, String> {
    spawn(root, 0, pin, None).await
}

async fn spawn(
    root: PathBuf,
    port: u16,
    pin: Option<String>,
    app: Option<tauri::AppHandle>,
) -> Result<LocalServer, String> {
    let root = std::fs::canonicalize(&root)
        .map_err(|err| format!("Cannot open that folder: {err}"))?;

    // The listener must be created and served on the same runtime, so the bind
    // happens inside the spawned task and the bound port is reported back.
    let (ready, bound) = tokio::sync::oneshot::channel();
    let task = tauri::async_runtime::spawn(async move {
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => listener,
            Err(err) => {
                let _ = ready.send(Err(err.to_string()));
                return;
            }
        };
        let actual_port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                let _ = ready.send(Err(err.to_string()));
                return;
            }
        };

        let ctx = Arc::new(ServerCtx {
            files: ServeDir::new(root.clone()),
            root,
            pin,
            app: app.clone(),
        });
        let router = Router::new().fallback(handle).with_state(ctx);

        if ready.send(Ok(actual_port)).is_err() {
            return;
        }

        if let Err(err) = axum::serve(listener, router).await {
            if let Some(app) = app {
                use tauri::Emitter;
                let _ = app.emit("qhs:log", format!("Local server stopped: {err}"));
            }
        }
    });

    match bound.await {
        Ok(Ok(actual_port)) => Ok(LocalServer {
            task,
            port: actual_port,
        }),
        Ok(Err(err)) => {
            task.abort();
            Err(if port == 0 {
                format!("Could not start the local server: {err}")
            } else {
                format!("Port {port} is already in use or unavailable ({err}).")
            })
        }
        Err(_) => {
            task.abort();
            Err("Could not start the local server.".into())
        }
    }
}

async fn handle(State(ctx): State<Arc<ServerCtx>>, req: Request) -> Response<Body> {
    let client = req
        .headers()
        .get("cf-connecting-ip")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("127.0.0.1")
        .to_string();
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();

    let response = route(ctx.clone(), req).await;
    ctx.log(format!(
        "{client} {method} {path} -> {}",
        response.status().as_u16()
    ));
    response
}

async fn route(ctx: Arc<ServerCtx>, req: Request) -> Response<Body> {
    let is_head = req.method().as_str() == "HEAD";

    if let Some(pin) = ctx.pin.as_deref() {
        if !authorized(req.headers(), pin) {
            return html_response(
                StatusCode::UNAUTHORIZED,
                error_page(
                    "PIN required",
                    "This shared folder is protected. Enter the PIN as the password \
                     (any username works).",
                    false,
                ),
                is_head,
                Some(("www-authenticate", "Basic realm=\"QHS\", charset=\"UTF-8\"")),
            );
        }
    }

    if req.method().as_str() != "GET" && !is_head {
        return html_response(
            StatusCode::METHOD_NOT_ALLOWED,
            error_page(
                "Read-only",
                "QHS only serves files. Uploads, edits and deletes are disabled.",
                false,
            ),
            false,
            Some(("allow", "GET, HEAD")),
        );
    }

    let raw_path = req.uri().path().to_string();
    let decoded = match percent_decode_str(&raw_path).decode_utf8() {
        Ok(value) => value.into_owned(),
        Err(_) => {
            return html_response(
                StatusCode::FORBIDDEN,
                error_page("Forbidden", "That path could not be decoded.", false),
                is_head,
                None,
            )
        }
    };
    if decoded.contains('\0') {
        return forbidden(is_head);
    }

    let normalized = decoded.replace('\\', "/");
    let parts: Vec<String> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(|part| part.to_string())
        .collect();

    if parts.iter().any(|part| part == "..") || !safe_part_names(&parts) {
        return forbidden(is_head);
    }

    let mut target = ctx.root.clone();
    for part in &parts {
        target.push(part);
    }

    let real = match std::fs::canonicalize(&target) {
        Ok(path) => path,
        Err(_) => {
            return html_response(
                StatusCode::NOT_FOUND,
                error_page(
                    "Not found",
                    "The file or folder you asked for does not exist.",
                    true,
                ),
                is_head,
                None,
            )
        }
    };
    if !real.starts_with(&ctx.root) {
        return forbidden(is_head);
    }

    let metadata = match std::fs::metadata(&real) {
        Ok(meta) => meta,
        Err(_) => {
            return html_response(
                StatusCode::NOT_FOUND,
                error_page("Not found", "The item is not available.", true),
                is_head,
                None,
            )
        }
    };

    if metadata.is_dir() {
        if !raw_path.ends_with('/') {
            let location = format!("{raw_path}/");
            return Response::builder()
                .status(StatusCode::MOVED_PERMANENTLY)
                .header(header::LOCATION, location)
                .header(header::CONTENT_LENGTH, "0")
                .body(Body::empty())
                .unwrap();
        }
        for index in ["index.html", "index.htm"] {
            let candidate = real.join(index);
            if std::fs::metadata(candidate).map(|m| m.is_file()).unwrap_or(false) {
                return serve_static(ctx, req).await;
            }
        }
        return match listing_document(&ctx.root, &real, ctx.pin.is_some()) {
            Ok(document) => html_response(StatusCode::OK, document, is_head, None),
            Err(_) => html_response(
                StatusCode::FORBIDDEN,
                error_page("Cannot list folder", "Windows denied access to this folder.", false),
                is_head,
                None,
            ),
        };
    }

    serve_static(ctx, req).await
}

async fn serve_static(ctx: Arc<ServerCtx>, req: Request) -> Response<Body> {
    match ctx.files.clone().oneshot(req).await {
        Ok(response) => response.map(Body::new),
        Err(err) => html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            error_page("Server error", &format!("Could not read the file: {err}"), true),
            false,
            None,
        ),
    }
}

fn forbidden(is_head: bool) -> Response<Body> {
    html_response(
        StatusCode::FORBIDDEN,
        error_page("Forbidden", "That path is outside the shared folder.", false),
        is_head,
        None,
    )
}

fn authorized(headers: &HeaderMap, pin: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let encoded = value
        .strip_prefix("Basic ")
        .or_else(|| value.strip_prefix("basic "));
    let Some(encoded) = encoded else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return false;
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return false;
    };
    let Some((_, password)) = text.split_once(':') else {
        return false;
    };
    constant_time_eq(password.as_bytes(), pin.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

fn safe_part_names(parts: &[String]) -> bool {
    #[cfg(windows)]
    {
        const RESERVED: [&str; 22] = [
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
            "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7",
            "LPT8", "LPT9",
        ];
        for part in parts {
            if part.contains(':') {
                return false;
            }
            let stem = part
                .split('.')
                .next()
                .unwrap_or("")
                .trim()
                .to_uppercase();
            if RESERVED.contains(&stem.as_str()) {
                return false;
            }
        }
    }
    let _ = parts;
    true
}

fn html_response(
    status: StatusCode,
    document: String,
    is_head: bool,
    extra: Option<(&'static str, &'static str)>,
) -> Response<Body> {
    let bytes = document.into_bytes();
    let length = bytes.len().to_string();
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_LENGTH, length)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("x-robots-tag", "noindex, nofollow")
        .header(
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:",
        );
    if let Some((key, value)) = extra {
        builder = builder.header(key, value);
    }
    let body = if is_head { Body::empty() } else { Body::from(bytes) };
    builder.body(body).unwrap()
}

fn listing_document(root: &Path, dir: &Path, pin_protected: bool) -> std::io::Result<String> {
    let relative = dir.strip_prefix(root).unwrap_or(Path::new(""));
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| component.as_os_str().to_str().map(str::to_string))
        .collect();

    let mut title_parts = vec![root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())];
    title_parts.extend(parts.iter().cloned());
    let title = title_parts.join(" / ");

    let mut crumbs = String::from("<a href=\"/\">Home</a>");
    let mut url = String::from("/");
    for part in &parts {
        url.push_str(&encode_segment(part));
        url.push('/');
        crumbs.push_str(" <span class=\"muted\">/</span> ");
        crumbs.push_str(&format!(
            "<a href=\"{url}\">{}</a>",
            escape_html(part)
        ));
    }

    let mut dir_url = String::from("/");
    for part in &parts {
        dir_url.push_str(&encode_segment(part));
        dir_url.push('/');
    }

    let mut entries: Vec<(bool, String, u64, Option<SystemTime>)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(info) = entry.metadata() else { continue };
        entries.push((info.is_dir(), name, info.len(), info.modified().ok()));
    }
    entries.sort_by(|a, b| {
        let a_key = (!a.0, a.1.to_lowercase());
        let b_key = (!b.0, b.1.to_lowercase());
        a_key.cmp(&b_key)
    });

    let mut rows = String::new();
    if !parts.is_empty() {
        let mut parent = String::from("/");
        for part in parts.iter().take(parts.len() - 1) {
            parent.push_str(&encode_segment(part));
            parent.push('/');
        }
        rows.push_str(&format!(
            "<tr><td class=\"name\"><a href=\"{parent}\">\
             <span class=\"ico\">&#8617;</span> ..</a></td>\
             <td class=\"size\">&mdash;</td><td class=\"date\"></td></tr>"
        ));
    }

    for (is_dir, name, size, modified) in &entries {
        let mut href = dir_url.clone();
        href.push_str(&encode_segment(name));
        if *is_dir {
            href.push('/');
        }
        let icon = if *is_dir { "&#128193;" } else { "&#128196;" };
        let size_text = if *is_dir {
            "&mdash;".to_string()
        } else {
            human_size(*size)
        };
        let date_text = modified
            .map(|time| {
                let local: DateTime<Local> = time.into();
                local.format("%Y-%m-%d %H:%M").to_string()
            })
            .unwrap_or_default();
        rows.push_str(&format!(
            "<tr><td class=\"name\"><a href=\"{href}\">\
             <span class=\"ico\">{icon}</span>{}</a></td>\
             <td class=\"size\">{size_text}</td><td class=\"date\">{date_text}</td></tr>",
            escape_html(name)
        ));
    }

    let table = if rows.is_empty() {
        String::from("<div class=\"empty\">This folder is empty.</div>")
    } else {
        format!(
            "<table><thead><tr><th>Name</th><th>Size</th><th>Modified</th>\
             </tr></thead><tbody>{rows}</tbody></table>"
        )
    };

    let count = entries.len();
    let access = if pin_protected { "PIN protected" } else { "Read-only" };
    let header_html = format!(
        "<div class=\"header\"><div><h1>{}</h1>\
         <div class=\"crumbs\">{crumbs}</div></div>\
         <div class=\"muted\" style=\"text-align:right;font-size:13px\">\
         {count} item{}<br><span class=\"badge\">{access}</span></div></div>",
        escape_html(&title),
        if count == 1 { "" } else { "s" }
    );

    Ok(page(&title, &format!("{header_html}<div class=\"card\">{table}</div>")))
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    for (index, unit) in UNITS.iter().enumerate() {
        if index == 0 {
            if value < 1024.0 {
                return format!("{bytes} B");
            }
        } else if value < 1024.0 || index == UNITS.len() - 1 {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

fn encode_segment(value: &str) -> String {
    utf8_percent_encode(value, URL_ENCODE_SET).to_string()
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(character),
        }
    }
    out
}

const BASE_CSS: &str = r#"
:root { color-scheme: light; }
* { box-sizing: border-box; }
body { margin: 0; padding: 36px 20px; background: #f5f7fb; color: #111827;
       font: 15px/1.55 "Segoe UI", system-ui, -apple-system, sans-serif; }
.wrap { max-width: 940px; margin: 0 auto; }
h1 { font-size: 19px; margin: 0 0 6px; word-break: break-word; }
.muted { color: #6b7280; }
.card { background: #fff; border: 1px solid #e5e7eb; border-radius: 14px;
        box-shadow: 0 1px 3px rgba(16,24,40,.06); overflow: hidden; }
.pad { padding: 24px; }
.footer { margin-top: 18px; text-align: center; color: #9ca3af; font-size: 12px; }
a { color: #1d4ed8; text-decoration: none; }
a:hover { text-decoration: underline; }
table { width: 100%; border-collapse: collapse; }
th, td { text-align: left; padding: 10px 16px; border-bottom: 1px solid #f1f5f9; }
tr:last-child td { border-bottom: none; }
tbody tr:hover td { background: #f8fafc; }
th { font-size: 11px; text-transform: uppercase; letter-spacing: .06em;
     color: #6b7280; background: #fafbfe; }
td.name a { display: flex; align-items: center; gap: 9px; word-break: break-all; }
td.size, td.date { color: #6b7280; font-size: 13px; white-space: nowrap; }
.empty { padding: 34px; text-align: center; color: #6b7280; }
.crumbs { display: flex; flex-wrap: wrap; gap: 7px; align-items: center; font-size: 13px; }
.header { display: flex; justify-content: space-between; gap: 16px;
          align-items: baseline; margin-bottom: 14px; }
.badge { display: inline-block; padding: 2px 9px; border-radius: 999px;
         background: #eef2ff; color: #3730a3; font-size: 11px; font-weight: 600; }
.btn { display: inline-block; margin-top: 8px; padding: 9px 16px; border-radius: 9px;
       background: #2563eb; color: #fff; }
.btn:hover { text-decoration: none; background: #1d4ed8; }
code { background: #f1f5f9; padding: 2px 5px; border-radius: 4px; font-size: 13px; }
"#;

fn page(title: &str, inner: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex, nofollow\">\
         <title>{}</title><style>{BASE_CSS}</style></head><body>\
         <div class=\"wrap\">{inner}\
         <div class=\"footer\">Served with QHS &middot; Quick Host Server</div>\
         </div></body></html>",
        escape_html(title)
    )
}

fn error_page(title: &str, message: &str, back: bool) -> String {
    let mut inner = format!(
        "<div class=\"card pad\"><h1>{}</h1><p class=\"muted\">{}</p>",
        escape_html(title),
        escape_html(message)
    );
    if back {
        inner.push_str("<a class=\"btn\" href=\"/\">Back to folder</a>");
    }
    inner.push_str("</div>");
    page(title, &inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    struct TestResponse {
        status: u16,
        headers: String,
        body: Vec<u8>,
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("qhs-srv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("hello.txt"), b"hello world").unwrap();
        std::fs::write(dir.join("sub").join("nested.txt"), b"nested").unwrap();
        dir
    }

    fn request(port: u16, method: &str, path: &str, headers: &[(&str, &str)]) -> TestResponse {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
        for (key, value) in headers {
            req.push_str(&format!("{key}: {value}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap();
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        TestResponse {
            status,
            headers: head,
            body: raw[split + 4..].to_vec(),
        }
    }

    async fn serve(tag: &str, pin: Option<&str>) -> (LocalServer, PathBuf) {
        let root = temp_root(tag);
        let server = start_for_tests(root.clone(), pin.map(str::to_string))
            .await
            .unwrap();
        (server, root)
    }

    #[tokio::test]
    async fn serves_listing_files_and_ranges() {
        let (server, root) = serve("files", None).await;

        let listing = request(server.port, "GET", "/", &[]);
        assert_eq!(listing.status, 200);
        let html = String::from_utf8_lossy(&listing.body);
        assert!(html.contains("hello.txt"), "listing should show files");
        assert!(html.contains("sub/"), "listing should show folders");

        let file = request(server.port, "GET", "/hello.txt", &[]);
        assert_eq!(file.status, 200);
        assert_eq!(file.body, b"hello world");
        assert!(file.headers.to_lowercase().contains("accept-ranges"));

        let ranged = request(server.port, "GET", "/hello.txt", &[("Range", "bytes=0-4")]);
        assert_eq!(ranged.status, 206);
        assert_eq!(ranged.body, b"hello");

        let head = request(server.port, "HEAD", "/hello.txt", &[]);
        assert_eq!(head.status, 200);
        assert!(head.body.is_empty());

        let missing = request(server.port, "GET", "/nope.txt", &[]);
        assert_eq!(missing.status, 404);

        let redirect = request(server.port, "GET", "/sub", &[]);
        assert_eq!(redirect.status, 301);

        server.stop();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn blocks_traversal_and_writes() {
        let (server, root) = serve("safety", None).await;

        for path in [
            "/../secret.txt",
            "/%2e%2e/secret.txt",
            "/..%5csecret.txt",
            "/sub/%2e%2e/%2e%2e/secret.txt",
        ] {
            let response = request(server.port, "GET", path, &[]);
            assert_eq!(response.status, 403, "path {path} should be blocked");
        }

        let post = request(server.port, "POST", "/", &[]);
        assert_eq!(post.status, 405);

        server.stop();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn enforces_pin_auth() {
        let (server, root) = serve("pin", Some("1234")).await;

        let anonymous = request(server.port, "GET", "/", &[]);
        assert_eq!(anonymous.status, 401);
        assert!(anonymous
            .headers
            .to_lowercase()
            .contains("www-authenticate: basic"));

        let credentials = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("visitor:1234")
        );
        let allowed = request(server.port, "GET", "/", &[("Authorization", &credentials)]);
        assert_eq!(allowed.status, 200);

        let wrong = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("visitor:0000")
        );
        let denied = request(server.port, "GET", "/", &[("Authorization", &wrong)]);
        assert_eq!(denied.status, 401);

        server.stop();
        let _ = std::fs::remove_dir_all(root);
    }
}



