use crate::config::{
    get_active_profile, load_api_profiles, normalize_endpoint, now_ms, truncate_chars, AppPaths,
    DEFAULT_MODEL,
};
use crate::usage::{record_generation_usage, UsageRecord};
use crate::workspace::MAX_REF_IMAGES;
use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Deserialize)]
struct UpstreamUsageMeta {
    #[serde(default)]
    usage: Option<UpstreamUsage>,
    #[serde(default)]
    data: Option<Vec<UpstreamImageMeta>>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize)]
struct UpstreamUsage {
    #[serde(default)]
    generated_images: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    total_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct UpstreamImageMeta {
    #[serde(default)]
    error: Option<Value>,
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        serde_json::to_string(&json!({ "error": { "message": msg } })).unwrap_or_default(),
    )
        .into_response()
}

fn is_valid_data_image(s: &str) -> bool {
    s.starts_with("data:image/jpeg;base64,")
        || s.starts_with("data:image/png;base64,")
        || s.starts_with("data:image/webp;base64,")
        || s.starts_with("data:image/bmp;base64,")
}

fn is_valid_http_url(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://")
}

pub async fn relay_generation(
    client: &reqwest::Client,
    paths: &AppPaths,
    address: &str,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Response {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let sec_fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if sec_fetch_site == "cross-site" || origin != address {
        return json_err(StatusCode::FORBIDDEN, "请从本机 ZH 洗图工具页面提交任务。");
    }

    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !ct.contains("application/json") {
        return json_err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "请求格式不正确。");
    }

    let store = load_api_profiles(paths);
    let Some(profile) = get_active_profile(&store).filter(|p| !p.api_key.trim().is_empty()) else {
        return json_err(
            StatusCode::UNAUTHORIZED,
            "生成服务未就绪，请先在右上角「API 管理」配置并启用 API Key。",
        );
    };

    if !is_valid_http_url(&profile.endpoint) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "当前启用的 API 接口地址无效，请在「API 管理」检查（需以 http:// 或 https:// 开头）。",
        );
    }

    let payload: Value = match serde_json::from_slice(body_bytes) {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::BAD_REQUEST, "无法解析请求数据。"),
    };

    let image_val = payload.get("image");
    let (normalized_image, ref_count): (Option<Value>, usize) = match image_val {
        Some(Value::String(s)) if is_valid_data_image(s) => (Some(Value::String(s.clone())), 1),
        Some(Value::Array(arr))
            if !arr.is_empty()
                && arr.len() <= MAX_REF_IMAGES
                && arr
                    .iter()
                    .all(|x| x.as_str().map(is_valid_data_image).unwrap_or(false)) =>
        {
            if arr.len() == 1 {
                (Some(arr[0].clone()), 1)
            } else {
                (Some(Value::Array(arr.clone())), arr.len())
            }
        }
        _ => (None, 0),
    };

    let prompt = payload
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let size = payload.get("size").and_then(|v| v.as_str()).unwrap_or("");

    let Some(norm_img) = normalized_image else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "请检查参考图（支持 1～10 张）、提示词与生成尺寸。",
        );
    };
    if prompt.trim().is_empty() || !matches!(size, "1K" | "1.5K" | "2K") {
        return json_err(
            StatusCode::BAD_REQUEST,
            "请检查参考图（支持 1～10 张）、提示词与生成尺寸。",
        );
    }

    let upstream_body = json!({
        "model": profile.model,
        "image": norm_img,
        "prompt": prompt,
        "size": size,
        "output_format": "png",
        "response_format": "b64_json",
        "watermark": profile.watermark,
    });

    let key = profile.api_key.clone();
    let timeout = Duration::from_secs(profile.timeout_sec.clamp(15, 600));
    let started = Instant::now();

    let resp = match client
        .post(&profile.endpoint)
        .timeout(timeout)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", key))
        .json(&upstream_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let err_code = if e.is_timeout() { "TIMEOUT" } else { "NETWORK" };
            record_generation_usage(
                paths,
                UsageRecord {
                    id: Uuid::new_v4().to_string(),
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    model: profile.model.clone(),
                    size: size.to_string(),
                    ref_count,
                    ok: false,
                    generated_images: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    estimated_cost: 0.0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    created_at: now_ms(),
                    error_code: err_code.to_string(),
                },
            );
            if e.is_timeout() {
                return json_err(
                    StatusCode::GATEWAY_TIMEOUT,
                    "等待生成超时，请先确认生成记录或适当调大超时时间。",
                );
            }
            return json_err(
                StatusCode::BAD_GATEWAY,
                "本机工具无法连接生成服务，请检查网络与「API 管理」中的接口地址。",
            );
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if !resp.status().is_success() {
        let err_text = resp.text().await.unwrap_or_default();
        record_generation_usage(
            paths,
            UsageRecord {
                id: Uuid::new_v4().to_string(),
                profile_id: profile.id.clone(),
                profile_name: profile.name.clone(),
                model: profile.model.clone(),
                size: size.to_string(),
                ref_count,
                ok: false,
                generated_images: 0,
                output_tokens: 0,
                total_tokens: 0,
                estimated_cost: 0.0,
                duration_ms: started.elapsed().as_millis() as u64,
                created_at: now_ms(),
                error_code: format!("HTTP_{}", status.as_u16()),
            },
        );
        let parsed = serde_json::from_str::<Value>(&err_text).ok();
        let mut message = parsed
            .as_ref()
            .and_then(|p| {
                p.get("error")
                    .and_then(|e| e.get("message").or_else(|| e.get("code")))
                    .and_then(|m| m.as_str())
                    .or_else(|| p.get("message").and_then(|m| m.as_str()))
            })
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("生成请求失败（HTTP {}）。", status.as_u16()));

        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            message = format!(
                "授权无效（HTTP {}），请在右上角「API 管理」检查或切换 API Key。",
                status.as_u16()
            );
        }
        let safe_msg = truncate_chars(&message.replace(&key, "••••"), 360);
        return json_err(status, &safe_msg);
    }

    let raw_bytes = match resp.bytes().await {
        Ok(b) => b,
        Err(_) => {
            record_generation_usage(
                paths,
                UsageRecord {
                    id: Uuid::new_v4().to_string(),
                    profile_id: profile.id.clone(),
                    profile_name: profile.name.clone(),
                    model: profile.model.clone(),
                    size: size.to_string(),
                    ref_count,
                    ok: false,
                    generated_images: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    estimated_cost: 0.0,
                    duration_ms: started.elapsed().as_millis() as u64,
                    created_at: now_ms(),
                    error_code: "READ_BODY_FAILED".to_string(),
                },
            );
            return json_err(StatusCode::BAD_GATEWAY, "读取生成结果时连接中断，请重试。");
        }
    };

    // 轻量解析 usage 元数据（不反序列化 b64_json，原样透传 raw_bytes）
    if let Ok(meta) = serde_json::from_slice::<UpstreamUsageMeta>(&raw_bytes) {
        let data_ok_count = meta
            .data
            .as_ref()
            .map(|items| items.iter().filter(|i| i.error.is_none()).count() as u64)
            .unwrap_or(0);
        let usage_imgs = meta
            .usage
            .as_ref()
            .and_then(|u| u.generated_images)
            .unwrap_or(0);
        let generated_images = if usage_imgs > 0 {
            usage_imgs
        } else {
            data_ok_count
        };
        let output_tokens = meta
            .usage
            .as_ref()
            .and_then(|u| u.output_tokens)
            .unwrap_or(0);
        let total_tokens = meta
            .usage
            .as_ref()
            .and_then(|u| u.total_tokens)
            .unwrap_or(output_tokens);
        let is_ok = meta.error.is_none() && generated_images > 0;
        let estimated_cost = if is_ok && profile.unit_price > 0.0 {
            (generated_images as f64) * profile.unit_price
        } else {
            0.0
        };
        record_generation_usage(
            paths,
            UsageRecord {
                id: Uuid::new_v4().to_string(),
                profile_id: profile.id.clone(),
                profile_name: profile.name.clone(),
                model: profile.model.clone(),
                size: size.to_string(),
                ref_count,
                ok: is_ok,
                generated_images: if is_ok { generated_images } else { 0 },
                output_tokens: if is_ok { output_tokens } else { 0 },
                total_tokens: if is_ok { total_tokens } else { 0 },
                estimated_cost,
                duration_ms: started.elapsed().as_millis() as u64,
                created_at: now_ms(),
                error_code: if is_ok {
                    String::new()
                } else {
                    "UPSTREAM_ERROR".to_string()
                },
            },
        );
    }

    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(raw_bytes))
        .unwrap_or_else(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "构造响应失败。"))
}

fn derive_models_url(endpoint: &str) -> Option<String> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if let Some(prefix) = trimmed.strip_suffix("/images/generations") {
        return Some(format!("{}/models", prefix));
    }
    if let Some(prefix) = trimmed.strip_suffix("/images/edits") {
        return Some(format!("{}/models", prefix));
    }
    None
}

pub async fn test_api_connection(client: &reqwest::Client, paths: &AppPaths, body: &Value) -> Value {
    let profile_id = body
        .get("profileId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();

    let mut endpoint = body
        .get("endpoint")
        .and_then(|v| v.as_str())
        .map(normalize_endpoint)
        .unwrap_or_default();
    let mut api_key = body
        .get("apiKey")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let mut model = body
        .get("model")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    if !profile_id.is_empty() && (api_key.is_empty() || endpoint.is_empty()) {
        let store = load_api_profiles(paths);
        if let Some(p) = store.profiles.iter().find(|p| p.id == profile_id) {
            if api_key.is_empty() {
                api_key = p.api_key.clone();
            }
            if endpoint.is_empty() {
                endpoint = p.endpoint.clone();
            }
            if model.is_empty() {
                model = p.model.clone();
            }
        }
    }

    if endpoint.is_empty() {
        endpoint = normalize_endpoint("");
    }
    if model.is_empty() {
        model = DEFAULT_MODEL.to_string();
    }

    if !is_valid_http_url(&endpoint) {
        return json!({
            "ok": false,
            "status": 0,
            "latencyMs": 0,
            "message": "接口地址格式无效，请以 https:// 或 http:// 开头。"
        });
    }
    if api_key.is_empty() {
        return json!({
            "ok": false,
            "status": 0,
            "latencyMs": 0,
            "message": "请先填写 API Key 再进行测试。"
        });
    }

    let started = Instant::now();
    let probe_timeout = Duration::from_secs(12);

    // 优先通过只读 GET .../models 验证鉴权，零生图费用
    if let Some(models_url) = derive_models_url(&endpoint) {
        if let Ok(r) = client
            .get(&models_url)
            .timeout(probe_timeout)
            .header(header::AUTHORIZATION, format!("Bearer {}", api_key))
            .send()
            .await
        {
            let ms = started.elapsed().as_millis() as u64;
            let code = r.status().as_u16();
            if r.status().is_success() {
                return json!({
                    "ok": true,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("连接成功，API Key 鉴权通过（耗时 {} ms）", ms)
                });
            }
            if code == 401 || code == 403 {
                return json!({
                    "ok": false,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("服务器已连通，但 API Key 无效或无权限（HTTP {}，耗时 {} ms）", code, ms)
                });
            }
            // 如果是 404/405 等（部分中转站不开放 /models），继续回退到空载荷探测目标接口
        }
    }

    // 回退：向目标生图端点发送空参数探测（不会触发真实生图扣费），检查连通性与鉴权
    match client
        .post(&endpoint)
        .timeout(probe_timeout)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", api_key))
        .json(&json!({ "model": model }))
        .send()
        .await
    {
        Ok(r) => {
            let ms = started.elapsed().as_millis() as u64;
            let code = r.status().as_u16();
            let text = r.text().await.unwrap_or_default();
            let safe_detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .map(|s| truncate_chars(&s.replace(&api_key, "••••"), 140))
                })
                .unwrap_or_default();

            if code == 401 || code == 403 {
                json!({
                    "ok": false,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("接口可连通，但 API Key 鉴权失败（HTTP {}，耗时 {} ms）", code, ms)
                })
            } else if code == 400 || code == 422 || (200..300).contains(&code) {
                json!({
                    "ok": true,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("接口连通正常且鉴权已通过（HTTP {}，耗时 {} ms）", code, ms)
                })
            } else if code == 404 {
                json!({
                    "ok": false,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("接口路径不存在（HTTP 404，耗时 {} ms），请检查接口地址或模型名称。", ms)
                })
            } else {
                let extra = if safe_detail.is_empty() {
                    String::new()
                } else {
                    format!("：{}", safe_detail)
                };
                json!({
                    "ok": false,
                    "status": code,
                    "latencyMs": ms,
                    "message": format!("上游返回异常（HTTP {}，耗时 {} ms）{}", code, ms, extra)
                })
            }
        }
        Err(e) => {
            let ms = started.elapsed().as_millis() as u64;
            let msg = if e.is_timeout() {
                format!("连接超时（{} ms），请检查网络或代理设置。", ms)
            } else {
                "无法连接到目标接口，请检查网络、代理或接口地址是否正确。".to_string()
            };
            json!({
                "ok": false,
                "status": 0,
                "latencyMs": ms,
                "message": msg
            })
        }
    }
}
