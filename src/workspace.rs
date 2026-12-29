use crate::annotate::{sanitize_marks, MarkItem};
use crate::config::{
    atomic_write_bytes, now_ms, read_json_safe, record_recent_project, truncate_chars, AppPaths,
    APP_NAME, APP_VERSION,
};
use chrono::{Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

pub const MAX_REF_IMAGES: usize = 10;

pub fn mime_by_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

pub fn is_valid_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/bmp"
    )
}

pub fn is_valid_asset_id(id: &str) -> bool {
    let Some((stem, ext)) = id.rsplit_once('.') else {
        return false;
    };
    if !(6..=90).contains(&stem.len()) {
        return false;
    }
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return false;
    }
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "bmp")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraRef {
    pub id: String,
    pub asset_id: String,
    pub file_name: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<MarkItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub version: u32,
    pub asset_id: String,
    pub prompt: String,
    pub size: String,
    pub ref_count: usize,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskItem {
    pub id: String,
    pub file_name: String,
    pub mime: String,
    pub src_asset_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<MarkItem>,
    pub extra_refs: Vec<ExtraRef>,
    pub prompt: String,
    pub checked: bool,
    pub state: String,
    pub msg: String,
    pub history: Vec<HistoryItem>,
    pub active_index: i32,
    pub next_version: u32,
    pub last_generated_prompt: String,
    pub suppress_auto_check: bool,
    pub compare_mode: bool,
    pub compare_pos: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    pub format: String,
    pub version: u32,
    pub project_path: String,
    pub project_name: String,
    pub dirty: bool,
    pub size: String,
    pub bulk_prompt: String,
    pub tasks: Vec<TaskItem>,
    pub saved_at: i64,
    pub updated_at: i64,
}

pub fn empty_workspace_state() -> WorkspaceState {
    WorkspaceState {
        format: "zh-xitu-project".to_string(),
        version: 1,
        project_path: String::new(),
        project_name: "未命名项目".to_string(),
        dirty: false,
        size: "2K".to_string(),
        bulk_prompt: String::new(),
        tasks: Vec::new(),
        saved_at: 0,
        updated_at: 0,
    }
}

fn valid_size(raw: Option<&str>) -> String {
    match raw {
        Some("1K") => "1K".to_string(),
        Some("1.5K") => "1.5K".to_string(),
        _ => "2K".to_string(),
    }
}

pub fn sanitize_workspace_state(raw: &Value) -> WorkspaceState {
    let Some(obj) = raw.as_object() else {
        return empty_workspace_state();
    };
    let size = valid_size(obj.get("size").and_then(|v| v.as_str()));
    let project_path = obj
        .get("projectPath")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let project_name = obj
        .get("projectName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(s, 120))
        .unwrap_or_else(|| {
            if !project_path.is_empty() {
                Path::new(&project_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| truncate_chars(s, 120))
                    .unwrap_or_else(|| "未命名项目".to_string())
            } else {
                "未命名项目".to_string()
            }
        });
    let bulk_prompt = obj
        .get("bulkPrompt")
        .and_then(|v| v.as_str())
        .map(|s| s.to_owned())
        .unwrap_or_default();

    let mut tasks = Vec::new();
    if let Some(arr) = obj.get("tasks").and_then(|v| v.as_array()) {
        for item in arr.iter() {
            let Some(t) = item.as_object() else {
                continue;
            };
            let src_asset_id = t
                .get("srcAssetId")
                .and_then(|v| v.as_str())
                .filter(|s| is_valid_asset_id(s))
                .map(|s| s.to_string())
                .unwrap_or_default();
            if src_asset_id.is_empty() {
                continue;
            }

            let mut extra_refs = Vec::new();
            if let Some(refs) = t.get("extraRefs").and_then(|v| v.as_array()) {
                for r in refs.iter().take(MAX_REF_IMAGES - 1) {
                    let Some(ro) = r.as_object() else { continue };
                    let r_asset_id = ro
                        .get("assetId")
                        .and_then(|v| v.as_str())
                        .filter(|s| is_valid_asset_id(s))
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    if r_asset_id.is_empty() {
                        continue;
                    }
                    let id = ro
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| truncate_chars(s, 80))
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    let file_name = ro
                        .get("fileName")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_owned())
                        .unwrap_or_else(|| "参考图.png".to_string());
                    let mime = ro
                        .get("mime")
                        .and_then(|v| v.as_str())
                        .filter(|s| is_valid_mime(s))
                        .unwrap_or("image/png")
                        .to_string();
                    let marks = sanitize_marks(ro.get("marks"));
                    extra_refs.push(ExtraRef {
                        id,
                        asset_id: r_asset_id,
                        file_name,
                        mime,
                        marks,
                    });
                }
            }

            let mut history = Vec::new();
            if let Some(hist) = t.get("history").and_then(|v| v.as_array()) {
                for h in hist.iter() {
                    let Some(ho) = h.as_object() else { continue };
                    let h_asset_id = ho
                        .get("assetId")
                        .and_then(|v| v.as_str())
                        .filter(|s| is_valid_asset_id(s))
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    if h_asset_id.is_empty() {
                        continue;
                    }
                    let id = ho
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(|s| truncate_chars(s, 80))
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    let version = ho
                        .get("version")
                        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
                        .map(|v| v.max(1) as u32)
                        .unwrap_or((history.len() + 1) as u32);
                    let prompt = ho
                        .get("prompt")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_owned())
                        .unwrap_or_default();
                    let h_size = valid_size(ho.get("size").and_then(|v| v.as_str()));
                    let ref_count =
                        ho.get("refCount")
                            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
                            .unwrap_or(1)
                            .clamp(1, MAX_REF_IMAGES as u64) as usize;
                    let created_at = ho
                        .get("createdAt")
                        .and_then(|v| v.as_i64())
                        .unwrap_or_else(now_ms);
                    history.push(HistoryItem {
                        id,
                        version,
                        asset_id: h_asset_id,
                        prompt,
                        size: h_size,
                        ref_count,
                        created_at,
                    });
                }
            }

            let active_index = if history.is_empty() {
                -1
            } else {
                let raw_idx = t
                    .get("activeIndex")
                    .and_then(|v| v.as_i64())
                    .unwrap_or((history.len() as i64) - 1);
                raw_idx.clamp(0, (history.len() as i64) - 1) as i32
            };
            let max_ver = history.iter().map(|h| h.version).max().unwrap_or(0);
            let next_version = t
                .get("nextVersion")
                .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
                .map(|v| (v as u32).max(max_ver.saturating_add(1)))
                .unwrap_or(max_ver.saturating_add(1));
            let raw_state = t.get("state").and_then(|v| v.as_str()).unwrap_or("");
            let clean_state = if raw_state == "error" {
                "error".to_string()
            } else if !history.is_empty() {
                "done".to_string()
            } else {
                "idle".to_string()
            };
            let msg = if clean_state == "error" {
                t.get("msg")
                    .and_then(|v| v.as_str())
                    .map(|s| truncate_chars(s, 300))
                    .unwrap_or_default()
            } else {
                String::new()
            };

            let id = t
                .get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 80))
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let file_name = t
                .get("fileName")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_owned())
                .unwrap_or_else(|| "图片.png".to_string());
            let mime = t
                .get("mime")
                .and_then(|v| v.as_str())
                .filter(|s| is_valid_mime(s))
                .unwrap_or("image/png")
                .to_string();
            let prompt = t
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned())
                .unwrap_or_default();
            let checked = t.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
            let last_generated_prompt = t
                .get("lastGeneratedPrompt")
                .and_then(|v| v.as_str())
                .map(|s| s.to_owned())
                .unwrap_or_default();
            let suppress_auto_check = t
                .get("suppressAutoCheck")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let compare_mode = t
                .get("compareMode")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                && !history.is_empty();
            let compare_pos = t
                .get("comparePos")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
                .unwrap_or(50.0)
                .clamp(0.0, 100.0);

            let marks = sanitize_marks(t.get("marks"));
            tasks.push(TaskItem {
                id,
                file_name,
                mime,
                src_asset_id,
                marks,
                extra_refs,
                prompt,
                checked,
                state: clean_state,
                msg,
                history,
                active_index,
                next_version,
                last_generated_prompt,
                suppress_auto_check,
                compare_mode,
                compare_pos,
            });
        }
    }

    WorkspaceState {
        format: "zh-xitu-project".to_string(),
        version: 1,
        project_path,
        project_name,
        dirty: obj.get("dirty").and_then(|v| v.as_bool()).unwrap_or(false),
        size,
        bulk_prompt,
        tasks,
        saved_at: obj.get("savedAt").and_then(|v| v.as_i64()).unwrap_or(0),
        updated_at: obj
            .get("updatedAt")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(now_ms),
    }
}

pub fn checked(raw: &Value) -> Result<WorkspaceState, String> {
    if raw["format"] != "zh-xitu-project" || raw["version"].as_u64() != Some(1) {
        return Err("不是受支持的 v1 .xitu 项目".into());
    }
    let tasks = raw["tasks"].as_array().ok_or("缺少任务列表")?;
    let mut state = sanitize_workspace_state(raw);
    let mut ids = HashSet::new();
    if tasks.len() != state.tasks.len() {
        return Err("项目含无效任务或原图标识，已停止操作".into());
    }
    for (t, v) in state.tasks.iter_mut().zip(tasks) {
        for (k, n) in [
            ("history", t.history.len()),
            ("extraRefs", t.extra_refs.len()),
        ] {
            if !v[k].is_null() && v[k].as_array().map(Vec::len) != Some(n) {
                return Err(format!("{} 的历史或参考图不完整", t.file_name));
            }
        }
        if !ids.insert(t.id.clone()) {
            return Err("任务标识重复".into());
        }
        match v["state"].as_str() {
            Some("queued") => t.state = "queued".into(),
            Some("running") => {
                t.state = "error".into();
                t.checked = false;
                t.msg = "上次请求结果未知，请先核对用量，未自动重发".into()
            }
            _ => {}
        }
    }
    Ok(state)
}

pub fn collect_asset_ids(state: &WorkspaceState) -> HashSet<String> {
    let mut ids = HashSet::new();
    for t in &state.tasks {
        ids.insert(t.src_asset_id.clone());
        for r in &t.extra_refs {
            ids.insert(r.asset_id.clone());
        }
        for h in &t.history {
            ids.insert(h.asset_id.clone());
        }
    }
    ids
}

pub fn restore(p: &AppPaths) -> Result<WorkspaceState, String> {
    if !p.workspace_state_path.exists() {
        return Ok(empty_workspace_state());
    }
    let st =
        checked(&read_json_safe(&p.workspace_state_path).ok_or("暂存文件损坏，未覆盖原文件")?)?;
    for id in collect_asset_ids(&st) {
        if !p.workspace_assets_dir.join(&id).is_file() {
            return Err(format!("暂存缺少资源 {id}"));
        }
    }
    Ok(st)
}
// Only list files owned by this app. Never traverse or remove external files or directories.
pub fn unused_files(p: &AppPaths, st: &WorkspaceState) -> Result<Vec<PathBuf>, String> {
    let keep = collect_asset_ids(st);
    let mut files = vec![];
    for f in fs::read_dir(&p.workspace_assets_dir).map_err(|e| e.to_string())? {
        let f = f.map_err(|e| e.to_string())?;
        let name = f.file_name().to_string_lossy().into_owned();
        if f.file_type().map_err(|e| e.to_string())?.is_file()
            && is_valid_asset_id(&name)
            && !keep.contains(&name)
            && name
                .split_once('.')
                .is_some_and(|(stem, _)| Uuid::parse_str(stem).is_ok())
        {
            files.push(f.path())
        }
    }
    Ok(files)
}
pub fn persist(p: &AppPaths, st: &WorkspaceState) -> Result<(), String> {
    let bytes = serde_json::to_vec(st).map_err(|e| format!("序列化暂存失败：{e}"))?;
    atomic_write_bytes(&p.workspace_state_path, &bytes)
}

fn current_zip_datetime() -> DateTime {
    let d = Local::now();
    DateTime::from_date_and_time(
        d.year().clamp(1980, 2107) as u16,
        d.month() as u8,
        d.day() as u8,
        d.hour() as u8,
        d.minute() as u8,
        d.second() as u8,
    )
    .unwrap_or_default()
}

pub fn save_project_to_file(
    paths: &AppPaths,
    state_input: &Value,
    target_path: &Path,
) -> Result<(WorkspaceState, u64), String> {
    let mut clean = checked(state_input)?;
    let abs_path = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(target_path)
    };
    let project_name = abs_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("未命名项目")
        .to_string();
    let saved_at = now_ms();
    let asset_ids: Vec<String> = collect_asset_ids(&clean).into_iter().collect();

    let mut total_bytes = 0u64;
    for id in &asset_ids {
        let p = paths.workspace_assets_dir.join(id);
        let n = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        total_bytes = total_bytes.saturating_add(n);
        if n > 128 << 20 || total_bytes > 64 << 30 {
            return Err("项目超过读取上限，请分拆项目".into());
        }
        if n == 0 || !p.is_file() {
            return Err("部分图片资源尚未同步完成，请稍后重试保存。".to_string());
        }
    }

    let project_meta = json!({
        "format": "zh-xitu-project",
        "version": 1,
        "app": APP_NAME,
        "appVersion": APP_VERSION,
        "projectName": project_name,
        "savedAt": saved_at,
        "size": clean.size,
        "bulkPrompt": clean.bulk_prompt,
        "tasks": clean.tasks,
    });
    let meta_bytes =
        serde_json::to_vec(&project_meta).map_err(|e| format!("序列化项目配置失败：{}", e))?;

    if meta_bytes.len() > 128 * 1024 * 1024 {
        return Err("项目元数据超过 128 MiB，请拆分项目".into());
    }
    if let Some(parent) = abs_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建保存目录失败：{}", e))?;
    }
    let tmp_path = abs_path.with_file_name(format!(
        "{}.{}.{}.tmp",
        abs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("project.xitu"),
        std::process::id(),
        saved_at
    ));

    let write_res: Result<(), String> = (|| {
        let file = File::create(&tmp_path).map_err(|e| format!("创建临时项目文件失败：{}", e))?;
        let mut zip = ZipWriter::new(file);
        let dt = current_zip_datetime();

        let meta_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(6))
            .last_modified_time(dt);
        zip.start_file("project.json", meta_opts)
            .map_err(|e| format!("写入项目元数据失败：{}", e))?;
        zip.write_all(&meta_bytes)
            .map_err(|e| format!("写入项目元数据失败：{}", e))?;

        let asset_opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .last_modified_time(dt);
        for id in &asset_ids {
            let src = paths.workspace_assets_dir.join(id);
            let mut f = File::open(&src).map_err(|e| format!("读取资源 {} 失败：{}", id, e))?;
            zip.start_file(format!("assets/{}", id), asset_opts)
                .map_err(|e| format!("打包资源 {} 失败：{}", id, e))?;
            let expected = f.metadata().map_err(|e| e.to_string())?.len();
            let copied = std::io::copy(&mut f, &mut zip)
                .map_err(|e| format!("写入资源 {} 失败：{}", id, e))?;
            if copied == 0 || copied != expected {
                return Err(format!("资源 {id} 读取不完整"));
            }
        }

        zip.finish()
            .and_then(|f| Ok(f.sync_all()?))
            .map_err(|e| format!("完成项目打包失败：{}", e))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = fs::rename(&tmp_path, &abs_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("无法替换项目，原文件未改动：{e}"));
    }
    let file_size = fs::metadata(&abs_path).map(|m| m.len()).unwrap_or(0);
    let abs_str = abs_path.to_string_lossy().to_string();
    clean.project_path = abs_str.clone();
    clean.project_name = project_name.clone();
    clean.dirty = false;
    clean.saved_at = saved_at;

    let updated = clean;
    let result_count: usize = updated.tasks.iter().map(|t| t.history.len()).sum();
    record_recent_project(
        paths,
        &abs_str,
        &updated.project_name,
        updated.tasks.len(),
        result_count,
    );
    Ok((updated, file_size))
}

pub fn load_project_from_zip(
    paths: &AppPaths,
    zip_path: &Path,
    bind_path: Option<&Path>,
    fallback_name: &str,
) -> Result<WorkspaceState, String> {
    let file = File::open(zip_path).map_err(|_| "无法打开项目文件。".to_string())?;
    let mut archive =
        ZipArchive::new(file).map_err(|_| "不是有效的 .xitu 项目文件。".to_string())?;

    let mut meta_str = String::new();
    {
        let entry = archive
            .by_name("project.json")
            .map_err(|_| "项目文件缺少 project.json，无法读取。".to_string())?;
        if entry.size() > 128 * 1024 * 1024 {
            return Err("项目元数据过大".into());
        }
        entry
            .take(128 * 1024 * 1024 + 1)
            .read_to_string(&mut meta_str)
            .map_err(|_| "读取 project.json 失败。".to_string())?;
    }

    let mut parsed: Value =
        serde_json::from_str(meta_str.strip_prefix('\u{FEFF}').unwrap_or(&meta_str))
            .map_err(|_| "项目配置 project.json 已损坏。".to_string())?;

    let valid_format = parsed.get("format").and_then(|v| v.as_str()) == Some("zh-xitu-project");
    let has_tasks = parsed.get("tasks").and_then(|v| v.as_array()).is_some();
    if !valid_format || !has_tasks {
        return Err("不是有效的 ZH 洗图项目文件。".to_string());
    }

    let bind_abs = bind_path.map(|p| {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(p)
        }
    });

    if let Some(obj) = parsed.as_object_mut() {
        let proj_path_str = bind_abs
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let proj_name = if let Some(ref p) = bind_abs {
            p.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("导入项目")
                .to_string()
        } else {
            obj.get("projectName")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    if fallback_name.trim().is_empty() {
                        "导入项目".to_string()
                    } else {
                        fallback_name.to_string()
                    }
                })
        };
        obj.insert("projectPath".to_string(), Value::String(proj_path_str));
        obj.insert("projectName".to_string(), Value::String(proj_name));
        obj.insert("dirty".to_string(), Value::Bool(false));
    }

    let mut clean = checked(&parsed)?;
    let asset_ids: Vec<String> = collect_asset_ids(&clean).into_iter().collect();

    // Fresh IDs prevent overwriting the current project if opening another one fails.
    let mut names = std::collections::HashMap::new();
    fs::create_dir_all(&paths.workspace_assets_dir).map_err(|e| e.to_string())?;
    let extracted = (|| -> Result<(), String> {
        let mut total = 0u64;
        for id in &asset_ids {
            let mut entry = archive
                .by_name(&format!("assets/{id}"))
                .map_err(|_| format!("项目缺少图片：{id}"))?;
            let n = entry.size();
            total = total.saturating_add(n);
            if n == 0 || n > 128 * 1024 * 1024 || total > 64 * 1024 * 1024 * 1024 {
                return Err("项目资源大小异常，已停止打开".into());
            }
            let new = format!("{}.{}", Uuid::new_v4(), id.rsplit_once('.').unwrap().1);
            let mut file = File::create_new(paths.workspace_assets_dir.join(&new))
                .map_err(|e| e.to_string())?;
            names.insert(id.clone(), new);
            if std::io::copy(&mut (&mut entry).take(n + 1), &mut file).map_err(|e| e.to_string())?
                != n
            {
                return Err("资源长度异常".into());
            }
        }
        Ok(())
    })();
    if let Err(e) = extracted {
        for id in names.values() {
            let _ = fs::remove_file(paths.workspace_assets_dir.join(id));
        }
        return Err(e);
    }
    for t in &mut clean.tasks {
        t.src_asset_id = names[&t.src_asset_id].clone();
        for r in &mut t.extra_refs {
            r.asset_id = names[&r.asset_id].clone()
        }
        for h in &mut t.history {
            h.asset_id = names[&h.asset_id].clone()
        }
    }
    let restored = clean;
    if let Some(ref p) = bind_abs {
        let result_count: usize = restored.tasks.iter().map(|t| t.history.len()).sum();
        record_recent_project(
            paths,
            &p.to_string_lossy(),
            &restored.project_name,
            restored.tasks.len(),
            result_count,
        );
    }
    Ok(restored)
}
