use crate::config::{
    atomic_write_json, now_ms, read_json_safe, record_recent_project, truncate_chars, AppPaths,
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
        .map(|s| truncate_chars(s.trim(), 500))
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
        .map(|s| truncate_chars(s, 16000))
        .unwrap_or_default();

    let mut tasks = Vec::new();
    if let Some(arr) = obj.get("tasks").and_then(|v| v.as_array()) {
        for item in arr.iter().take(500) {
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
                        .map(|s| truncate_chars(s, 200))
                        .unwrap_or_else(|| "参考图.png".to_string());
                    let mime = ro
                        .get("mime")
                        .and_then(|v| v.as_str())
                        .filter(|s| is_valid_mime(s))
                        .unwrap_or("image/png")
                        .to_string();
                    extra_refs.push(ExtraRef {
                        id,
                        asset_id: r_asset_id,
                        file_name,
                        mime,
                    });
                }
            }

            let mut history = Vec::new();
            if let Some(hist) = t.get("history").and_then(|v| v.as_array()) {
                for h in hist.iter().take(200) {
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
                        .map(|s| truncate_chars(s, 16000))
                        .unwrap_or_default();
                    let h_size = valid_size(ho.get("size").and_then(|v| v.as_str()));
                    let ref_count = ho
                        .get("refCount")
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
                .map(|v| (v as u32).max(max_ver + 1))
                .unwrap_or(max_ver + 1);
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
                .map(|s| truncate_chars(s, 200))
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
                .map(|s| truncate_chars(s, 16000))
                .unwrap_or_default();
            let checked = t.get("checked").and_then(|v| v.as_bool()).unwrap_or(false);
            let last_generated_prompt = t
                .get("lastGeneratedPrompt")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s, 16000))
                .unwrap_or_default();
            let suppress_auto_check = t
                .get("suppressAutoCheck")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let compare_mode =
                t.get("compareMode").and_then(|v| v.as_bool()).unwrap_or(false) && !history.is_empty();
            let compare_pos = t
                .get("comparePos")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
                .unwrap_or(50.0)
                .clamp(0.0, 100.0);

            tasks.push(TaskItem {
                id,
                file_name,
                mime,
                src_asset_id,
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

pub fn filter_existing_workspace_assets(paths: &AppPaths, mut state: WorkspaceState) -> WorkspaceState {
    let mut clean_tasks = Vec::new();
    for mut t in state.tasks {
        if !paths.workspace_assets_dir.join(&t.src_asset_id).exists() {
            continue;
        }
        t.extra_refs
            .retain(|r| paths.workspace_assets_dir.join(&r.asset_id).exists());
        t.history
            .retain(|h| paths.workspace_assets_dir.join(&h.asset_id).exists());
        t.active_index = if t.history.is_empty() {
            -1
        } else {
            t.active_index.clamp(0, (t.history.len() as i32) - 1)
        };
        t.compare_mode = t.compare_mode && !t.history.is_empty();
        if t.state != "error" {
            t.state = if t.history.is_empty() {
                "idle".to_string()
            } else {
                "done".to_string()
            };
        }
        clean_tasks.push(t);
    }
    state.tasks = clean_tasks;
    state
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

pub fn gc_workspace_assets(paths: &AppPaths, keep_ids: &HashSet<String>) {
    if let Ok(entries) = fs::read_dir(&paths.workspace_assets_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if !keep_ids.contains(name) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

pub fn read_workspace_state(paths: &AppPaths) -> WorkspaceState {
    let Some(parsed) = read_json_safe(&paths.workspace_state_path) else {
        return empty_workspace_state();
    };
    filter_existing_workspace_assets(paths, sanitize_workspace_state(&parsed))
}

pub fn write_workspace_state(
    paths: &AppPaths,
    mut state: WorkspaceState,
    gc: bool,
) -> Result<WorkspaceState, String> {
    state.updated_at = now_ms();
    fs::create_dir_all(&paths.workspace_assets_dir)
        .map_err(|e| format!("创建工作区目录失败：{}", e))?;
    atomic_write_json(&paths.workspace_state_path, &state)?;
    if gc {
        gc_workspace_assets(paths, &collect_asset_ids(&state));
    }
    Ok(state)
}

pub fn reset_workspace(paths: &AppPaths) -> Result<WorkspaceState, String> {
    let empty = empty_workspace_state();
    fs::create_dir_all(&paths.workspace_assets_dir)
        .map_err(|e| format!("创建工作区目录失败：{}", e))?;
    atomic_write_json(&paths.workspace_state_path, &empty)?;
    gc_workspace_assets(paths, &HashSet::new());
    Ok(empty)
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
    let mut clean = sanitize_workspace_state(state_input);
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

    for id in &asset_ids {
        let p = paths.workspace_assets_dir.join(id);
        if !p.exists() {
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
    let meta_bytes = serde_json::to_vec_pretty(&project_meta)
        .map_err(|e| format!("序列化项目配置失败：{}", e))?;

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
            std::io::copy(&mut f, &mut zip).map_err(|e| format!("写入资源 {} 失败：{}", id, e))?;
        }

        zip.finish().map_err(|e| format!("完成项目打包失败：{}", e))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if fs::rename(&tmp_path, &abs_path).is_err() {
        fs::copy(&tmp_path, &abs_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("保存项目文件失败：{}", e)
        })?;
        let _ = fs::remove_file(&tmp_path);
    }

    let file_size = fs::metadata(&abs_path).map(|m| m.len()).unwrap_or(0);
    let abs_str = abs_path.to_string_lossy().to_string();
    clean.project_path = abs_str.clone();
    clean.project_name = project_name.clone();
    clean.dirty = false;
    clean.saved_at = saved_at;

    let updated = write_workspace_state(paths, clean, true)?;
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
    let mut archive = ZipArchive::new(file).map_err(|_| "不是有效的 .xitu 项目文件。".to_string())?;

    let mut meta_str = String::new();
    {
        let mut entry = archive
            .by_name("project.json")
            .map_err(|_| "项目文件缺少 project.json，无法读取。".to_string())?;
        entry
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

    let clean = sanitize_workspace_state(&parsed);
    let asset_ids: Vec<String> = collect_asset_ids(&clean).into_iter().collect();

    let stage_dir = paths
        .workspace_dir
        .join(format!("stage-{}-{}", std::process::id(), now_ms()));
    fs::create_dir_all(&stage_dir).map_err(|e| format!("创建临时解压目录失败：{}", e))?;

    let extract_res: Result<(), String> = (|| {
        for id in &asset_ids {
            let entry_name = format!("assets/{}", id);
            let mut entry = archive
                .by_name(&entry_name)
                .map_err(|_| format!("项目文件缺少图片资源：{}", id))?;
            let mut out = File::create(stage_dir.join(id))
                .map_err(|e| format!("解压图片资源 {} 失败：{}", id, e))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("写入图片资源 {} 失败：{}", id, e))?;
        }
        fs::create_dir_all(&paths.workspace_assets_dir)
            .map_err(|e| format!("创建工作区资源目录失败：{}", e))?;
        for id in &asset_ids {
            let src = stage_dir.join(id);
            let dst = paths.workspace_assets_dir.join(id);
            if fs::rename(&src, &dst).is_err() {
                fs::copy(&src, &dst).map_err(|e| format!("移动资源 {} 失败：{}", id, e))?;
                let _ = fs::remove_file(&src);
            }
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    extract_res?;

    let restored = write_workspace_state(paths, clean, true)?;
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
