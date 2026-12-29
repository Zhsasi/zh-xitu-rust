use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const APP_NAME: &str = "ZH洗图工具";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_ARK_ENDPOINT: &str =
    "https://ark.cn-beijing.volces.com/api/v3/images/generations";
pub const DEFAULT_MODEL: &str = "doubao-seedream-5-5-261028";
pub const DEFAULT_TIMEOUT_SEC: u64 = 300;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub profiles_path: PathBuf,
    pub usage_path: PathBuf,
    pub templates_path: PathBuf,
    pub recent_projects_path: PathBuf,

    pub workspace_assets_dir: PathBuf,
    pub workspace_state_path: PathBuf,
}
impl AppPaths {
    pub fn resolve() -> Self {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        Self::at(
            std::env::var_os("ZHXITU_NATIVE_DATA_DIR")
                .filter(|x| !x.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| base.join("ZH洗图工具-Native")),
        )
    }
    pub fn at(data_dir: PathBuf) -> Self {
        let workspace_dir = data_dir.join("workspace");
        Self {
            profiles_path: data_dir.join("api-profiles.dpapi"),
            usage_path: data_dir.join("api-usage.json"),
            templates_path: data_dir.join("prompt-templates.json"),
            recent_projects_path: data_dir.join("recent-projects.json"),
            workspace_assets_dir: workspace_dir.join("assets"),
            workspace_state_path: workspace_dir.join("state.json"),
            data_dir,
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{}", e))?;
    }
    let tmp = path.with_file_name(format!("{}.tmp", Uuid::new_v4()));
    let res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = fs::File::create_new(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入 {} 失败，原文件已保留：{e}", path.display()));
    }
    Ok(())
}

pub fn atomic_write_json<T: Serialize>(path: &Path, val: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(val).map_err(|e| format!("JSON 序列化失败：{}", e))?;
    atomic_write_bytes(path, text.as_bytes())
}

pub fn read_json_safe(path: &Path) -> Option<Value> {
    if !path.exists() {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    serde_json::from_str(trimmed).ok()
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

// ---------- API 配置管理（多配置，旧版配置仅手动导入）----------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiProfile {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
    pub timeout_sec: u64,
    pub watermark: bool,
    pub remark: String,
    #[serde(default)]
    pub volc_ak: String,
    #[serde(default)]
    pub volc_sk: String,
    #[serde(default)]
    pub unit_price: f64,
    #[serde(default)]
    pub budget_limit: f64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiProfilesStore {
    pub version: u32,
    pub active_profile_id: String,
    pub profiles: Vec<ApiProfile>,
    pub updated_at: i64,
}

pub fn normalize_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_ARK_ENDPOINT.to_string();
    }
    truncate_chars(trimmed, 400)
}

pub fn sanitize_profiles(raw_profiles: &Value, raw_active_id: Option<&str>) -> ApiProfilesStore {
    let now = now_ms();
    let mut profiles = Vec::new();
    if let Some(arr) = raw_profiles.as_array() {
        for (idx, item) in arr.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let api_key = obj
                .get("apiKey")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), 512))
                .unwrap_or_default();
            let endpoint = normalize_endpoint(
                obj.get("endpoint")
                    .and_then(|v| v.as_str())
                    .unwrap_or(DEFAULT_ARK_ENDPOINT),
            );
            let model = obj
                .get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 160))
                .unwrap_or_else(|| DEFAULT_MODEL.to_string());
            let name = obj
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 60))
                .unwrap_or_else(|| format!("API 配置 {}", idx + 1));
            let id = obj
                .get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 80))
                .unwrap_or_else(|| format!("api-{}", Uuid::new_v4()));
            let timeout_sec = obj
                .get("timeoutSec")
                .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
                .unwrap_or(DEFAULT_TIMEOUT_SEC)
                .clamp(15, 600);
            let watermark = obj
                .get("watermark")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let remark = obj
                .get("remark")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), 120))
                .unwrap_or_default();
            let volc_ak = obj
                .get("volcAk")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), 256))
                .unwrap_or_default();
            let volc_sk = obj
                .get("volcSk")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), 256))
                .unwrap_or_default();
            let unit_price = obj
                .get("unitPrice")
                .and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
                })
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
                .clamp(0.0, 10_000.0);
            let budget_limit = obj
                .get("budgetLimit")
                .and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
                })
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
                .clamp(0.0, 10_000_000.0);
            let updated_at = obj
                .get("updatedAt")
                .and_then(|v| v.as_i64())
                .filter(|&t| t > 0)
                .unwrap_or(now);

            profiles.push(ApiProfile {
                id,
                name,
                endpoint,
                api_key,
                model,
                timeout_sec,
                watermark,
                remark,
                volc_ak,
                volc_sk,
                unit_price,
                budget_limit,
                updated_at,
            });
        }
    }

    let wanted = raw_active_id.unwrap_or("").trim();
    let active_profile_id = if !wanted.is_empty() && profiles.iter().any(|p| p.id == wanted) {
        wanted.to_string()
    } else if let Some(first_with_key) = profiles.iter().find(|p| !p.api_key.is_empty()) {
        first_with_key.id.clone()
    } else {
        profiles.first().map(|p| p.id.clone()).unwrap_or_default()
    };

    ApiProfilesStore {
        version: 1,
        active_profile_id,
        profiles,
        updated_at: now,
    }
}

// Current-user DPAPI; never mirror credentials into a plaintext legacy file.
fn dpapi(input: &[u8], seal: bool) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().map_err(|_| "配置过大")?,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut dst = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // Input remains alive across the synchronous call; DPAPI allocates dst via LocalAlloc.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        if ok == 0 || dst.pbData.is_null() {
            return Err(format!(
                "Windows 凭据操作失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let bytes = std::slice::from_raw_parts(dst.pbData, dst.cbData as usize).to_vec();
        LocalFree(dst.pbData.cast());
        Ok(bytes)
    }
}
pub fn try_load(paths: &AppPaths) -> Result<ApiProfilesStore, String> {
    if !paths.profiles_path.exists() {
        return Ok(sanitize_profiles(&Value::Null, None));
    }
    let raw = fs::read(&paths.profiles_path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&dpapi(&raw, false)?).map_err(|e| e.to_string())
}
pub fn load_api_profiles(paths: &AppPaths) -> ApiProfilesStore {
    try_load(paths).unwrap_or_else(|_| sanitize_profiles(&Value::Null, None))
}
pub fn save_api_profiles(paths: &AppPaths, store: &ApiProfilesStore) -> Result<(), String> {
    let raw = serde_json::to_vec(store).map_err(|e| e.to_string())?;
    atomic_write_bytes(&paths.profiles_path, &dpapi(&raw, true)?)
}
pub fn get_active_profile(store: &ApiProfilesStore) -> Option<&ApiProfile> {
    if !store.active_profile_id.is_empty() {
        if let Some(p) = store
            .profiles
            .iter()
            .find(|p| p.id == store.active_profile_id)
        {
            return Some(p);
        }
    }
    store.profiles.first()
}

pub fn profile_has_volc_creds(p: &ApiProfile) -> bool {
    !p.volc_ak.trim().is_empty() && !p.volc_sk.trim().is_empty()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptTemplate {
    pub id: String,
    pub name: String,
    pub content: String,
    pub tag: String,
    pub pinned: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub used_at: i64,
}

pub fn sanitize_templates(list: &Value) -> Option<Vec<PromptTemplate>> {
    let arr = list.as_array()?;
    let now = now_ms();
    let mut out = Vec::new();
    for raw in arr.iter() {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let content = obj
            .get("content")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if content.is_empty() {
            continue;
        }
        let fallback_name = truncate_chars(
            &content.split_whitespace().collect::<Vec<_>>().join(" "),
            14,
        );
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 60))
            .unwrap_or(fallback_name);
        let tag = obj
            .get("tag")
            .and_then(|v| v.as_str())
            .map(|s| truncate_chars(s.trim(), 20))
            .unwrap_or_default();
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 80))
            .unwrap_or_else(|| format!("tpl-{}-{}", now, out.len()));
        let pinned = obj.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
        let created_at = obj.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(now);
        let updated_at = obj.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(now);
        let used_at = obj.get("usedAt").and_then(|v| v.as_i64()).unwrap_or(0);

        out.push(PromptTemplate {
            id,
            name,
            content,
            tag,
            pinned,
            created_at,
            updated_at,
            used_at,
        });
    }
    Some(out)
}

pub fn read_templates_file(paths: &AppPaths) -> Value {
    let src = &paths.templates_path;
    let Some(parsed) = read_json_safe(src) else {
        return json!({ "exists": false, "templates": [] });
    };
    let arr = if parsed.is_array() {
        &parsed
    } else {
        parsed.get("templates").unwrap_or(&Value::Null)
    };
    let templates = sanitize_templates(arr).unwrap_or_default();
    json!({ "exists": true, "templates": templates })
}

pub fn write_templates_file(paths: &AppPaths, templates: &[PromptTemplate]) -> Result<(), String> {
    atomic_write_json(
        &paths.templates_path,
        &json!({
            "version": 1,
            "updatedAt": now_ms(),
            "templates": templates,
        }),
    )
}

// ---------- 最近项目记录 ----------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentProjectEntry {
    pub name: String,
    pub path: String,
    pub saved_at: i64,
    pub task_count: usize,
    pub result_count: usize,
}

pub fn read_recent_projects(paths: &AppPaths) -> Vec<Value> {
    let Some(raw) = read_json_safe(&paths.recent_projects_path) else {
        return Vec::new();
    };
    let Some(arr) = raw.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|x| {
            let p = x.get("path")?.as_str()?.trim();
            if p.is_empty() {
                return None;
            }
            let fallback = Path::new(p)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("未命名项目");
            let name = x
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(fallback);
            Some(json!({
                "name": truncate_chars(name, 120),
                "path": p,
                "savedAt": x.get("savedAt").and_then(|v| v.as_i64()).unwrap_or(0),
                "taskCount": x.get("taskCount").and_then(|v| v.as_u64()).unwrap_or(0),
                "resultCount": x.get("resultCount").and_then(|v| v.as_u64()).unwrap_or(0),
                "exists": Path::new(p).exists(),
            }))
        })
        .take(12)
        .collect()
}

pub fn record_recent_project(
    paths: &AppPaths,
    proj_path: &str,
    project_name: &str,
    task_count: usize,
    result_count: usize,
) {
    if proj_path.is_empty() {
        return;
    }
    let lower = proj_path.to_lowercase();
    let mut list: Vec<RecentProjectEntry> = read_recent_projects(paths)
        .into_iter()
        .filter_map(|v| {
            let p = v.get("path")?.as_str()?.to_string();
            if p.to_lowercase() == lower {
                return None;
            }
            Some(RecentProjectEntry {
                name: v
                    .get("name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                path: p,
                saved_at: v.get("savedAt").and_then(|n| n.as_i64()).unwrap_or(0),
                task_count: v.get("taskCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
                result_count: v.get("resultCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
            })
        })
        .collect();

    let name = if project_name.trim().is_empty() {
        Path::new(proj_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名项目")
            .to_string()
    } else {
        project_name.to_string()
    };

    list.insert(
        0,
        RecentProjectEntry {
            name: truncate_chars(&name, 120),
            path: proj_path.to_string(),
            saved_at: now_ms(),
            task_count,
            result_count,
        },
    );
    list.truncate(10);
    let _ = atomic_write_json(&paths.recent_projects_path, &list);
}

pub fn clear_recent_projects(paths: &AppPaths, remove_path: &str) {
    if remove_path.trim().is_empty() {
        let _ = atomic_write_bytes(&paths.recent_projects_path, b"[]");
        return;
    }
    let lower = remove_path.to_lowercase();
    let list: Vec<RecentProjectEntry> = read_recent_projects(paths)
        .into_iter()
        .filter_map(|v| {
            let p = v.get("path")?.as_str()?.to_string();
            if p.to_lowercase() == lower {
                return None;
            }
            Some(RecentProjectEntry {
                name: v
                    .get("name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string(),
                path: p,
                saved_at: v.get("savedAt").and_then(|n| n.as_i64()).unwrap_or(0),
                task_count: v.get("taskCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
                result_count: v.get("resultCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
            })
        })
        .collect();
    let _ = atomic_write_json(&paths.recent_projects_path, &list);
}
