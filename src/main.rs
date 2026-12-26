#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod relay;
mod usage;
mod workspace;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use config::{
    active_profile_has_key, atomic_write_bytes, clear_recent_projects, get_active_profile,
    load_api_profiles, now_ms, profile_has_volc_creds, profiles_to_client_json,
    read_recent_projects, read_templates_file, sanitize_profiles, sanitize_templates,
    save_api_profiles, write_templates_file, AppPaths, APP_NAME, APP_VERSION,
};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use workspace::{
    is_valid_asset_id, load_project_from_zip, mime_by_ext, read_workspace_state, reset_workspace,
    sanitize_workspace_state, save_project_to_file, write_workspace_state,
};

const EMBEDDED_HTML: &[u8] = include_bytes!("../xitu.html");
const EMBEDDED_ICON: &[u8] = include_bytes!("../icon.png");

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DETACHED_PROCESS: u32 = 0x00000008;

const MAX_BODY_IMAGES: usize = 150 * 1024 * 1024;
const MAX_ASSET_BYTES: usize = 50 * 1024 * 1024;
const MAX_PROJECT_IMPORT_BYTES: usize = 512 * 1024 * 1024;
const MAX_STATE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEMPLATES_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
struct AppState {
    paths: Arc<AppPaths>,
    client: reqwest::Client,
    host_port: String,
    address: String,
    dev_html_path: Option<PathBuf>,
    last_ping: Arc<AtomicI64>,
    bye_at: Arc<AtomicI64>,
    busy_dialog: Arc<AtomicUsize>,
}

struct BusyDialogGuard(Arc<AtomicUsize>);
impl BusyDialogGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}
impl Drop for BusyDialogGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn json_ok(val: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string()),
    )
        .into_response()
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        serde_json::to_string(&json!({ "error": { "message": msg } })).unwrap_or_default(),
    )
        .into_response()
}

fn check_local_origin(headers: &HeaderMap, address: &str) -> bool {
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        == Some("cross-site")
    {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if origin != address {
            return false;
        }
    }
    true
}

fn show_message_box(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_TOPMOST,
    };
    let title: Vec<u16> = APP_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let body: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_TOPMOST,
        );
    }
}

fn ensure_desktop_shortcut(paths: &AppPaths) {
    if std::env::var("ZHXITU_NO_BROWSER").ok().as_deref() == Some("1") {
        return;
    }
    if cfg!(debug_assertions) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_escaped = exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$desktop = [Environment]::GetFolderPath('Desktop')\n\
         $lnk = Join-Path $desktop '{app}.lnk'\n\
         $ws = New-Object -ComObject WScript.Shell\n\
         if (Test-Path $lnk) {{\n\
           try {{ if ($ws.CreateShortcut($lnk).TargetPath -eq '{exe}') {{ exit 0 }} }} catch {{}}\n\
         }}\n\
         $s = $ws.CreateShortcut($lnk)\n\
         $s.TargetPath = '{exe}'\n\
         $s.WorkingDirectory = Split-Path '{exe}'\n\
         $s.IconLocation = '{exe},0'\n\
         $s.Description = '{app}'\n\
         $s.Save()",
        app = APP_NAME,
        exe = exe_escaped
    );
    let tmp = std::env::temp_dir().join(format!("zhxitu-lnk-{}.ps1", std::process::id()));
    if fs::write(&tmp, format!("\u{FEFF}{}", script)).is_ok() {
        let status = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&tmp)
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let _ = fs::remove_file(&tmp);
        if let Ok(s) = status {
            if s.success() {
                let _ = fs::create_dir_all(&paths.data_dir);
                let _ = fs::write(&paths.marker_path, format!("{}", now_ms()));
            }
        }
    }
}

fn find_app_browser() -> Option<PathBuf> {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    let pf86 = std::env::var("ProgramFiles(x86)")
        .unwrap_or_else(|_| r"C:\Program Files (x86)".to_string());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();

    let candidates = [
        PathBuf::from(&pf86).join(r"Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(&pf).join(r"Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(&pf).join(r"Google\Chrome\Application\chrome.exe"),
        PathBuf::from(&pf86).join(r"Google\Chrome\Application\chrome.exe"),
        PathBuf::from(&local).join(r"Google\Chrome\Application\chrome.exe"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

fn open_browser(address: &str) {
    if std::env::var("ZHXITU_NO_BROWSER").ok().as_deref() == Some("1") {
        return;
    }
    let url = format!("{}/", address);
    if let Some(exe) = find_app_browser() {
        let _ = Command::new(exe)
            .arg(format!("--app={}", url))
            .arg("--window-size=1320,880")
            .creation_flags(DETACHED_PROCESS)
            .spawn();
    } else {
        let _ = Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn default_dialog_dir(initial_dir: &str) -> PathBuf {
    if !initial_dir.is_empty() {
        let p = PathBuf::from(initial_dir);
        if p.exists() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let desktop = PathBuf::from(&home).join("Desktop");
        if desktop.exists() {
            return desktop;
        }
        return PathBuf::from(home);
    }
    PathBuf::from(".")
}

fn sanitize_dialog_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    let base = if trimmed.is_empty() {
        "未命名洗图项目"
    } else {
        trimmed
    };
    let stem = base
        .strip_suffix(".xitu")
        .or_else(|| base.strip_suffix(".XITU"))
        .unwrap_or(base);
    format!("{}.xitu", stem)
}

// ---------- 安全头与本机 Host 中间件 ----------

async fn security_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        == Some(state.host_port.as_str());

    let mut resp = if !host_ok {
        json_err(StatusCode::FORBIDDEN, "请通过本机工具启动入口访问。")
    } else {
        next.run(req).await
    };

    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    resp
}

// ---------- 路由处理 ----------

async fn serve_index(State(state): State<AppState>) -> Response {
    let raw_bytes = if let Some(ref p) = state.dev_html_path {
        fs::read(p).unwrap_or_else(|_| EMBEDDED_HTML.to_vec())
    } else {
        EMBEDDED_HTML.to_vec()
    };
    let bytes = match String::from_utf8(raw_bytes) {
        Ok(html) => html.replace("{{APP_VERSION}}", APP_VERSION).into_bytes(),
        Err(e) => e.into_bytes(),
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        bytes,
    )
        .into_response()
}

async fn serve_favicon() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "image/png")],
        EMBEDDED_ICON,
    )
        .into_response()
}

async fn api_status(State(state): State<AppState>) -> Response {
    let store = load_api_profiles(&state.paths);
    let active = get_active_profile(&store);
    json_ok(json!({
        "service": "zh-xitu",
        "appName": APP_NAME,
        "version": APP_VERSION,
        "configKeyAvailable": active_profile_has_key(&store),
        "configMessage": "",
        "activeProfileId": store.active_profile_id,
        "activeProfileName": active.map(|p| p.name.as_str()).unwrap_or(""),
        "activeModel": active.map(|p| p.model.as_str()).unwrap_or(""),
        "activeEndpoint": active.map(|p| p.endpoint.as_str()).unwrap_or(""),
        "activeHasVolcCreds": active.map(profile_has_volc_creds).unwrap_or(false),
        "profileCount": store.profiles.len(),
    }))
}

async fn api_ping(State(state): State<AppState>) -> StatusCode {
    state.last_ping.store(now_ms(), Ordering::SeqCst);
    state.bye_at.store(0, Ordering::SeqCst);
    StatusCode::NO_CONTENT
}

async fn api_bye(State(state): State<AppState>) -> StatusCode {
    state.bye_at.store(now_ms(), Ordering::SeqCst);
    StatusCode::NO_CONTENT
}

// ---------- API 管理路由 ----------

async fn api_get_profiles(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let store = load_api_profiles(&state.paths);
    json_ok(profiles_to_client_json(&store))
}

async fn api_put_profiles(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "无法解析配置数据。"),
    };
    let Some(list) = parsed.get("profiles") else {
        return json_err(StatusCode::BAD_REQUEST, "配置格式不正确。");
    };
    if !list.is_array() {
        return json_err(StatusCode::BAD_REQUEST, "配置格式不正确。");
    }
    let active_id = parsed.get("activeProfileId").and_then(|v| v.as_str());
    let store = sanitize_profiles(list, active_id);
    if let Err(e) = save_api_profiles(&state.paths, &store) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    let mut out = profiles_to_client_json(&store);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("ok".to_string(), Value::Bool(true));
    }
    json_ok(out)
}

async fn api_test_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let result = relay::test_api_connection(&state.client, &state.paths, &parsed).await;
    json_ok(result)
}

async fn api_config_prompt(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let store = load_api_profiles(&state.paths);
    json_ok(json!({
        "ok": true,
        "useModal": true,
        "configKeyAvailable": active_profile_has_key(&store),
    }))
}

// ---------- API 用量统计 & 火山余额查询路由 ----------

async fn api_usage_summary(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let profiles_store = load_api_profiles(&state.paths);
    let filter_pid = params.get("profileId").map(|s| s.as_str());
    let summary = usage::build_usage_summary(&state.paths, &profiles_store, filter_pid);
    json_ok(summary)
}

async fn api_usage_reset(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let pid = parsed
        .get("profileId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Err(e) = usage::reset_usage_stats(&state.paths, pid) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    let profiles_store = load_api_profiles(&state.paths);
    let mut summary = usage::build_usage_summary(&state.paths, &profiles_store, None);
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("ok".to_string(), Value::Bool(true));
    }
    json_ok(summary)
}

async fn api_volc_balance(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let result = usage::query_volc_balance(&state.client, &state.paths, &parsed).await;
    json_ok(result)
}

// ---------- 提示词模板路由 ----------

async fn api_get_templates(State(state): State<AppState>) -> Response {
    json_ok(read_templates_file(&state.paths))
}

async fn api_put_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "无法解析请求数据。"),
    };
    let Some(templates) = parsed.get("templates").and_then(sanitize_templates) else {
        return json_err(StatusCode::BAD_REQUEST, "模板格式不正确。");
    };
    if let Err(e) = write_templates_file(&state.paths, &templates) {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    json_ok(json!({ "ok": true, "templates": templates }))
}

// ---------- 工作区资产 & 状态路由 ----------

async fn api_get_asset(
    State(state): State<AppState>,
    AxumPath(raw_id): AxumPath<String>,
) -> Response {
    let asset_id = percent_decode_str(&raw_id).decode_utf8_lossy().to_string();
    if !is_valid_asset_id(&asset_id) {
        return json_err(StatusCode::BAD_REQUEST, "无效的图片资源标识。");
    }
    let file_path = state.paths.workspace_assets_dir.join(&asset_id);
    if !file_path.exists() {
        return json_err(StatusCode::NOT_FOUND, "图片资源不存在。");
    }
    let ext = asset_id.rsplit('.').next().unwrap_or("");
    let ct = mime_by_ext(ext).unwrap_or("application/octet-stream");
    match tokio::fs::read(&file_path).await {
        Ok(bytes) => (StatusCode::OK, [(header::CONTENT_TYPE, ct)], bytes).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "读取图片资源失败。"),
    }
}

async fn api_put_asset(
    State(state): State<AppState>,
    AxumPath(raw_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let asset_id = percent_decode_str(&raw_id).decode_utf8_lossy().to_string();
    if !is_valid_asset_id(&asset_id) {
        return json_err(StatusCode::BAD_REQUEST, "无效的图片资源标识。");
    }
    if body.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "图片内容为空。");
    }
    let file_path = state.paths.workspace_assets_dir.join(&asset_id);
    let size = body.len();
    let write_res = tokio::task::spawn_blocking(move || atomic_write_bytes(&file_path, &body))
        .await
        .unwrap_or_else(|_| Err("写入图片资源任务失败。".to_string()));
    match write_res {
        Ok(()) => json_ok(json!({ "ok": true, "assetId": asset_id, "size": size })),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn api_get_workspace_state(State(state): State<AppState>) -> Response {
    let paths = state.paths.clone();
    let st = tokio::task::spawn_blocking(move || read_workspace_state(&paths))
        .await
        .unwrap_or_else(|_| workspace::empty_workspace_state());
    json_ok(serde_json::to_value(st).unwrap_or_else(|_| json!({})))
}

async fn api_save_workspace_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "无法解析请求数据。"),
    };
    let gc = parsed.get("gc").and_then(|v| v.as_bool()).unwrap_or(false);
    let state_input = parsed.get("state").unwrap_or(&parsed);
    let clean = sanitize_workspace_state(state_input);
    let paths = state.paths.clone();
    let res = tokio::task::spawn_blocking(move || write_workspace_state(&paths, clean, gc))
        .await
        .unwrap_or_else(|_| Err("保存工作区状态失败。".to_string()));
    match res {
        Ok(saved) => json_ok(json!({ "ok": true, "updatedAt": saved.updated_at })),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn api_reset_workspace(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let paths = state.paths.clone();
    let res = tokio::task::spawn_blocking(move || reset_workspace(&paths))
        .await
        .unwrap_or_else(|_| Err("重置工作区失败。".to_string()));
    match res {
        Ok(st) => json_ok(json!({ "ok": true, "state": st })),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

// ---------- .xitu 项目保存 / 打开 / 导入 / 最近项目 ----------

async fn api_project_save(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "无法解析请求数据。"),
    };
    let paths = state.paths.clone();
    let state_input = match parsed.get("state") {
        Some(v) if v.is_object() => v.clone(),
        _ => serde_json::to_value(read_workspace_state(&paths)).unwrap_or_else(|_| json!({})),
    };

    let save_as = parsed
        .get("saveAs")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut target_path = if !save_as {
        parsed
            .get("path")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };

    if target_path.is_empty() {
        let init_dir = state_input
            .get("projectPath")
            .and_then(|v| v.as_str())
            .and_then(|p| Path::new(p).parent())
            .map(|d| d.to_string_lossy().to_string())
            .unwrap_or_default();
        let def_name = parsed
            .get("suggestedName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                state_input
                    .get("projectName")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or("未命名洗图项目")
            .to_string();

        let _guard = BusyDialogGuard::new(state.busy_dialog.clone());
        let picked = tokio::task::spawn_blocking(move || {
            rfd::FileDialog::new()
                .set_title("保存 ZH 洗图项目")
                .add_filter("ZH洗图项目 (*.xitu)", &["xitu"])
                .add_filter("所有文件 (*.*)", &["*"])
                .set_directory(default_dialog_dir(&init_dir))
                .set_file_name(sanitize_dialog_filename(&def_name))
                .save_file()
        })
        .await
        .ok()
        .flatten();

        match picked {
            Some(p) => target_path = p.to_string_lossy().to_string(),
            None => return json_ok(json!({ "cancelled": true })),
        }
    }

    if !target_path.to_ascii_lowercase().ends_with(".xitu") {
        target_path.push_str(".xitu");
    }

    let res = tokio::task::spawn_blocking(move || {
        save_project_to_file(&paths, &state_input, Path::new(&target_path))
    })
    .await
    .unwrap_or_else(|_| Err("保存项目失败。".to_string()));

    match res {
        Ok((st, file_size)) => json_ok(json!({ "ok": true, "state": st, "fileSize": file_size })),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn api_project_open(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let mut target_path = parsed
        .get("path")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let paths = state.paths.clone();
    if target_path.is_empty() {
        let cur = read_workspace_state(&paths);
        let init_dir = if !cur.project_path.is_empty() {
            Path::new(&cur.project_path)
                .parent()
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let _guard = BusyDialogGuard::new(state.busy_dialog.clone());
        let picked = tokio::task::spawn_blocking(move || {
            rfd::FileDialog::new()
                .set_title("打开 ZH 洗图项目")
                .add_filter("ZH洗图项目 (*.xitu)", &["xitu"])
                .add_filter("所有文件 (*.*)", &["*"])
                .set_directory(default_dialog_dir(&init_dir))
                .pick_file()
        })
        .await
        .ok()
        .flatten();

        match picked {
            Some(p) => target_path = p.to_string_lossy().to_string(),
            None => return json_ok(json!({ "cancelled": true })),
        }
    }

    if !Path::new(&target_path).exists() {
        return json_err(
            StatusCode::NOT_FOUND,
            &format!("找不到项目文件（可能已被移动或删除）：{}", target_path),
        );
    }

    let res = tokio::task::spawn_blocking(move || {
        let p = PathBuf::from(&target_path);
        load_project_from_zip(&paths, &p, Some(&p), "")
    })
    .await
    .unwrap_or_else(|_| Err("读取项目失败。".to_string()));

    match res {
        Ok(st) => json_ok(json!({ "ok": true, "state": st })),
        Err(e) => json_err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn api_project_import(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    if body.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "项目文件内容为空。");
    }
    let header_name = headers
        .get("x-project-name")
        .and_then(|v| v.to_str().ok())
        .map(|s| percent_decode_str(s).decode_utf8_lossy().to_string())
        .unwrap_or_else(|| "导入项目".to_string());
    let fallback_name = Path::new(&header_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("导入项目")
        .to_string();

    let paths = state.paths.clone();
    let res = tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&paths.workspace_dir).map_err(|e| format!("创建目录失败：{}", e))?;
        let tmp_zip = paths
            .workspace_dir
            .join(format!("import-{}-{}.xitu", std::process::id(), now_ms()));
        fs::write(&tmp_zip, &body).map_err(|e| format!("写入临时项目失败：{}", e))?;
        let load_res = load_project_from_zip(&paths, &tmp_zip, None, &fallback_name);
        let _ = fs::remove_file(&tmp_zip);
        load_res
    })
    .await
    .unwrap_or_else(|_| Err("导入项目失败。".to_string()));

    match res {
        Ok(st) => json_ok(json!({ "ok": true, "state": st })),
        Err(e) => json_err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn api_recent_projects(State(state): State<AppState>) -> Response {
    json_ok(json!({ "projects": read_recent_projects(&state.paths) }))
}

async fn api_clear_recent_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_local_origin(&headers, &state.address) {
        return json_err(StatusCode::FORBIDDEN, "非法来源。");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let remove_path = parsed.get("path").and_then(|v| v.as_str()).unwrap_or("");
    clear_recent_projects(&state.paths, remove_path);
    json_ok(json!({ "ok": true, "projects": read_recent_projects(&state.paths) }))
}

async fn api_images(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    relay::relay_generation(&state.client, &state.paths, &state.address, &headers, &body).await
}

async fn fallback_not_found() -> Response {
    json_err(StatusCode::NOT_FOUND, "页面或接口不存在。")
}

#[tokio::main]
async fn main() {
    let paths = Arc::new(AppPaths::resolve());
    let host = "127.0.0.1";
    let port: u16 = std::env::var("ZHXITU_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&p| p > 0)
        .unwrap_or(15381);
    let host_port = format!("{}:{}", host, port);
    let address = format!("http://{}", host_port);

    let cli_project_arg: Option<PathBuf> = std::env::args()
        .skip(1)
        .find(|a| a.to_ascii_lowercase().ends_with(".xitu") && Path::new(a).exists())
        .map(PathBuf::from);

    // 1) 单实例检测：如果已有实例运行，则通知其打开项目并拉起窗口
    if let Ok(local_client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(1200))
        .build()
    {
        if let Ok(r) = local_client.get(format!("{}/api/status", address)).send().await {
            if r.status().is_success() {
                if let Ok(st) = r.json::<Value>().await {
                    if st.get("service").and_then(|v| v.as_str()) == Some("zh-xitu") {
                        let running_ver = st.get("version").and_then(|v| v.as_str()).unwrap_or("");
                        if !running_ver.is_empty() && running_ver != APP_VERSION {
                            show_message_box(&format!(
                                "检测到另一版本（v{}）正在运行，请先关闭该窗口后再启动当前版本（v{}）。",
                                running_ver, APP_VERSION
                            ));
                            return;
                        }
                        if let Some(ref proj) = cli_project_arg {
                            let abs = fs::canonicalize(proj).unwrap_or_else(|_| proj.clone());
                            let _ = local_client
                                .post(format!("{}/api/project/open", address))
                                .header(header::ORIGIN, &address)
                                .json(&json!({ "path": abs.to_string_lossy() }))
                                .send()
                                .await;
                        }
                        open_browser(&address);
                        return;
                    }
                }
            }
        }
    }

    // 2) 首次使用创建桌面快捷方式（仅 Release 正常启动）
    ensure_desktop_shortcut(&paths);

    // 3) 若命令行 / 双击传入 .xitu，启动前提前加载到工作区
    if let Some(ref proj) = cli_project_arg {
        let abs = fs::canonicalize(proj).unwrap_or_else(|_| proj.clone());
        if let Err(e) = load_project_from_zip(&paths, &abs, Some(&abs), "") {
            show_message_box(&format!("打开项目失败：{}", e));
        }
    }

    // 4) 预先执行一次旧配置兼容迁移
    let _ = load_api_profiles(&paths);

    let dev_html_path = std::env::var("ZHXITU_DEV_HTML")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("Failed to create HTTP client");

    let state = AppState {
        paths: paths.clone(),
        client,
        host_port: host_port.clone(),
        address: address.clone(),
        dev_html_path,
        last_ping: Arc::new(AtomicI64::new(0)),
        bye_at: Arc::new(AtomicI64::new(0)),
        busy_dialog: Arc::new(AtomicUsize::new(0)),
    };

    // 5) 心跳自动退出后台任务
    if std::env::var("ZHXITU_NO_AUTO_EXIT").ok().as_deref() != Some("1") {
        let started_at = now_ms();
        let last_ping = state.last_ping.clone();
        let bye_at = state.bye_at.clone();
        let busy_dialog = state.busy_dialog.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                ticker.tick().await;
                if busy_dialog.load(Ordering::SeqCst) > 0 {
                    continue;
                }
                let now = now_ms();
                let bye = bye_at.load(Ordering::SeqCst);
                let ping = last_ping.load(Ordering::SeqCst);
                if bye > 0 && now - bye > 4_000 {
                    std::process::exit(0);
                }
                if ping > 0 && now - ping > 120_000 {
                    std::process::exit(0);
                }
                if ping == 0 && now - started_at > 180_000 {
                    std::process::exit(0);
                }
            }
        });
    }

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/favicon.png", get(serve_favicon))
        .route("/api/status", get(api_status))
        .route("/api/ping", get(api_ping).post(api_ping))
        .route("/api/bye", get(api_bye).post(api_bye))
        .route(
            "/api/config/profiles",
            get(api_get_profiles)
                .put(api_put_profiles)
                .layer(DefaultBodyLimit::max(MAX_TEMPLATES_BYTES)),
        )
        .route("/api/config/test", post(api_test_config))
        .route("/api/config/prompt", post(api_config_prompt))
        .route("/api/usage/summary", get(api_usage_summary))
        .route("/api/usage/reset", post(api_usage_reset))
        .route("/api/usage/balance", post(api_volc_balance))
        .route(
            "/api/templates",
            get(api_get_templates)
                .put(api_put_templates)
                .layer(DefaultBodyLimit::max(MAX_TEMPLATES_BYTES)),
        )
        .route(
            "/api/workspace/assets/{id}",
            get(api_get_asset)
                .put(api_put_asset)
                .layer(DefaultBodyLimit::max(MAX_ASSET_BYTES)),
        )
        .route(
            "/api/workspace/state",
            get(api_get_workspace_state)
                .put(api_save_workspace_state)
                .post(api_save_workspace_state)
                .layer(DefaultBodyLimit::max(MAX_STATE_BYTES)),
        )
        .route("/api/workspace/reset", post(api_reset_workspace))
        .route(
            "/api/project/save",
            post(api_project_save).layer(DefaultBodyLimit::max(MAX_STATE_BYTES)),
        )
        .route("/api/project/open", post(api_project_open))
        .route(
            "/api/project/import",
            post(api_project_import).layer(DefaultBodyLimit::max(MAX_PROJECT_IMPORT_BYTES)),
        )
        .route("/api/projects/recent", get(api_recent_projects))
        .route("/api/projects/recent/clear", post(api_clear_recent_projects))
        .route(
            "/api/images",
            post(api_images).layer(DefaultBodyLimit::max(MAX_BODY_IMAGES)),
        )
        .fallback(fallback_not_found)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ))
        .with_state(state);

    let addr: SocketAddr = host_port.parse().expect("Invalid bind address");
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            show_message_box(&format!(
                "启动失败（{}），端口 {} 可能被占用。",
                e, port
            ));
            std::process::exit(1);
        }
    };

    if std::env::var("ZHXITU_NO_BROWSER").ok().as_deref() == Some("1") {
        println!("ZHXITU_READY {}", address);
    } else {
        open_browser(&address);
    }

    if let Err(e) = axum::serve(listener, app).await {
        let _ = fs::create_dir_all(&paths.data_dir);
        let _ = fs::write(paths.data_dir.join("error.log"), format!("{}", e));
        show_message_box(&format!("服务运行异常：{}", e));
        std::process::exit(1);
    }
}
