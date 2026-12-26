use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const APP_NAME: &str = "ZH洗图工具";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SIBLING_NAME: &str = "ZH图片工具";
pub const LEGACY_NAME: &str = "洗图工具";

pub const DEFAULT_ARK_ENDPOINT: &str = "https://ark.cn-beijing.volces.com/api/v3/images/generations";
pub const DEFAULT_MODEL: &str = "doubao-seedream-5-5-261028";
pub const DEFAULT_TIMEOUT_SEC: u64 = 240;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub config_path: PathBuf,
    pub sibling_config_path: PathBuf,
    pub legacy_config_path: PathBuf,
    pub profiles_path: PathBuf,
    pub usage_path: PathBuf,
    pub templates_path: PathBuf,
    pub sibling_templates_path: PathBuf,
    pub recent_projects_path: PathBuf,
    pub workspace_dir: PathBuf,
    pub workspace_assets_dir: PathBuf,
    pub workspace_state_path: PathBuf,
    pub marker_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let app_data_root = std::env::var("APPDATA")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var("USERPROFILE").ok().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));

        let data_dir = std::env::var("ZHXITU_DATA_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| app_data_root.join(APP_NAME));

        let sibling_data_dir = app_data_root.join(SIBLING_NAME);
        let legacy_data_dir = app_data_root.join(LEGACY_NAME);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));

        let workspace_dir = data_dir.join("workspace");
        let workspace_assets_dir = workspace_dir.join("assets");
        let workspace_state_path = workspace_dir.join("state.json");

        Self {
            config_path: data_dir.join("ark-config.json"),
            sibling_config_path: sibling_data_dir.join("ark-config.json"),
            legacy_config_path: legacy_data_dir.join("ark-config.json"),
            profiles_path: data_dir.join("api-profiles.json"),
            usage_path: data_dir.join("api-usage.json"),
            templates_path: data_dir.join("prompt-templates.json"),
            sibling_templates_path: sibling_data_dir.join("prompt-templates.json"),
            recent_projects_path: data_dir.join("recent-projects.json"),
            marker_path: data_dir.join("shortcut-created"),
            data_dir,
            exe_dir,
            workspace_dir,
            workspace_assets_dir,
            workspace_state_path,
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
    let tmp = path.with_file_name(format!(
        "{}.{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("tmp"),
        std::process::id(),
        now_ms()
    ));
    fs::write(&tmp, data).map_err(|e| format!("写入临时文件失败：{}", e))?;
    if fs::rename(&tmp, path).is_err() {
        fs::write(path, data).map_err(|e| format!("写入文件失败：{}", e))?;
        let _ = fs::remove_file(&tmp);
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

// ---------- API 配置管理（多配置 + 自动继承旧版 ark-config.json）----------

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

pub fn mask_api_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let len = chars.len();
    if len == 0 {
        return String::new();
    }
    if len <= 8 {
        return "••••••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[len - 4..].iter().collect();
    format!("{}••••{}", head, tail)
}

fn read_legacy_key_from(path: &Path) -> String {
    read_json_safe(path)
        .and_then(|v| v.get("ARK_API_KEY").and_then(|k| k.as_str()).map(|s| s.trim().to_string()))
        .unwrap_or_default()
}

pub fn read_legacy_key(paths: &AppPaths) -> String {
    for p in [
        &paths.config_path,
        &paths.sibling_config_path,
        &paths.legacy_config_path,
        &paths.exe_dir.join("ark-config.json"),
    ] {
        let k = read_legacy_key_from(p);
        if !k.is_empty() {
            return k;
        }
    }
    String::new()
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
        for (idx, item) in arr.iter().take(100).enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let api_key = obj
                .get("apiKey")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(s.trim(), 512))
                .unwrap_or_default();
            let endpoint = normalize_endpoint(
                obj.get("endpoint").and_then(|v| v.as_str()).unwrap_or(DEFAULT_ARK_ENDPOINT),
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

pub fn load_api_profiles(paths: &AppPaths) -> ApiProfilesStore {
    if let Some(parsed) = read_json_safe(&paths.profiles_path) {
        let active = parsed.get("activeProfileId").and_then(|v| v.as_str());
        let list = parsed.get("profiles").unwrap_or(&Value::Null);
        let store = sanitize_profiles(list, active);
        if !store.profiles.is_empty() {
            return store;
        }
    }

    // 首次升级或尚未建立 api-profiles.json 时，自动兼容继承旧版 ark-config.json
    let legacy_key = read_legacy_key(paths);
    if !legacy_key.is_empty() {
        let now = now_ms();
        let profile = ApiProfile {
            id: "default-ark".to_string(),
            name: "默认 · 火山方舟 Seedream".to_string(),
            endpoint: DEFAULT_ARK_ENDPOINT.to_string(),
            api_key: legacy_key,
            model: DEFAULT_MODEL.to_string(),
            timeout_sec: DEFAULT_TIMEOUT_SEC,
            watermark: false,
            remark: "自动继承本机已有配置".to_string(),
            volc_ak: String::new(),
            volc_sk: String::new(),
            unit_price: 0.0,
            budget_limit: 0.0,
            updated_at: now,
        };
        let store = ApiProfilesStore {
            version: 1,
            active_profile_id: profile.id.clone(),
            profiles: vec![profile],
            updated_at: now,
        };
        let _ = save_api_profiles(paths, &store);
        return store;
    }

    ApiProfilesStore {
        version: 1,
        active_profile_id: String::new(),
        profiles: Vec::new(),
        updated_at: now_ms(),
    }
}

pub fn save_api_profiles(paths: &AppPaths, store: &ApiProfilesStore) -> Result<(), String> {
    atomic_write_json(&paths.profiles_path, store)?;
    // 同步当前启用的 Key 到本程序自己的 ark-config.json，保持向后兼容（不修改兄弟工具目录）
    if let Some(active) = get_active_profile(store) {
        if !active.api_key.is_empty() {
            let _ = atomic_write_json(&paths.config_path, &json!({ "ARK_API_KEY": active.api_key }));
        }
    } else {
        let _ = fs::remove_file(&paths.config_path);
    }
    Ok(())
}

pub fn get_active_profile(store: &ApiProfilesStore) -> Option<&ApiProfile> {
    if !store.active_profile_id.is_empty() {
        if let Some(p) = store.profiles.iter().find(|p| p.id == store.active_profile_id) {
            return Some(p);
        }
    }
    store.profiles.first()
}

pub fn active_profile_has_key(store: &ApiProfilesStore) -> bool {
    get_active_profile(store)
        .map(|p| !p.api_key.trim().is_empty())
        .unwrap_or(false)
}

pub fn profile_has_volc_creds(p: &ApiProfile) -> bool {
    !p.volc_ak.trim().is_empty() && !p.volc_sk.trim().is_empty()
}

pub fn profiles_to_client_json(store: &ApiProfilesStore) -> Value {
    let active = get_active_profile(store);
    let profiles_json: Vec<Value> = store
        .profiles
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "endpoint": p.endpoint,
                "apiKey": p.api_key,
                "apiKeyMasked": mask_api_key(&p.api_key),
                "hasKey": !p.api_key.trim().is_empty(),
                "model": p.model,
                "timeoutSec": p.timeout_sec,
                "watermark": p.watermark,
                "remark": p.remark,
                "volcAk": p.volc_ak,
                "volcSk": p.volc_sk,
                "volcAkMasked": mask_api_key(&p.volc_ak),
                "volcSkMasked": mask_api_key(&p.volc_sk),
                "hasVolcCreds": profile_has_volc_creds(p),
                "unitPrice": p.unit_price,
                "budgetLimit": p.budget_limit,
                "updatedAt": p.updated_at,
            })
        })
        .collect();

    json!({
        "activeProfileId": store.active_profile_id,
        "profiles": profiles_json,
        "configKeyAvailable": active_profile_has_key(store),
        "activeProfileName": active.map(|p| p.name.as_str()).unwrap_or(""),
        "activeModel": active.map(|p| p.model.as_str()).unwrap_or(""),
        "activeEndpoint": active.map(|p| p.endpoint.as_str()).unwrap_or(""),
        "activeHasVolcCreds": active.map(profile_has_volc_creds).unwrap_or(false),
        "profileCount": store.profiles.len(),
    })
}

// ---------- 提示词模板持久化 ----------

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
    for raw in arr.iter().take(500) {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let content = obj
            .get("content")
            .and_then(|v| v.as_str())
            .map(|s| truncate_chars(s.trim(), 8000))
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
    let src = if paths.templates_path.exists() {
        Some(&paths.templates_path)
    } else if paths.sibling_templates_path.exists() {
        Some(&paths.sibling_templates_path)
    } else {
        None
    };
    let Some(src) = src else {
        return json!({ "exists": false, "templates": [] });
    };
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
                name: v.get("name").and_then(|s| s.as_str()).unwrap_or("").to_string(),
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
                name: v.get("name").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                path: p,
                saved_at: v.get("savedAt").and_then(|n| n.as_i64()).unwrap_or(0),
                task_count: v.get("taskCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
                result_count: v.get("resultCount").and_then(|n| n.as_u64()).unwrap_or(0) as usize,
            })
        })
        .collect();
    let _ = atomic_write_json(&paths.recent_projects_path, &list);
}
