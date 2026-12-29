use crate::config::{
    atomic_write_json, get_active_profile, load_api_profiles, now_ms, profile_has_volc_creds,
    read_json_safe, truncate_chars, ApiProfilesStore, AppPaths,
};
use chrono::{Datelike, Local, TimeZone, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type HmacSha256 = Hmac<Sha256>;

const MAX_USAGE_RECORDS: usize = 2000;
const VOLC_BILLING_HOST: &str = "open.volcengineapi.com";
const VOLC_BILLING_REGION: &str = "cn-beijing";
const VOLC_BILLING_SERVICE: &str = "billing";
const VOLC_BILLING_VERSION: &str = "2022-01-01";
const BALANCE_CACHE_TTL_MS: i64 = 30_000;

static USAGE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_usage() -> std::sync::MutexGuard<'static, ()> {
    USAGE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn round4(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 10_000.0).round() / 10_000.0
}

fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    (v * 100.0).round() / 100.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub model: String,
    pub size: String,
    pub ref_count: usize,
    pub ok: bool,
    pub generated_images: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost: f64,
    pub duration_ms: u64,
    pub created_at: i64,
    #[serde(default)]
    pub error_code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileUsageTotals {
    pub total_requests: u64,
    pub success_requests: u64,
    pub failed_requests: u64,
    pub total_images: u64,
    pub total_output_tokens: u64,
    pub total_tokens: u64,
    pub total_estimated_cost: f64,
    pub last_used_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedVolcBalance {
    pub available_balance: String,
    pub cash_balance: String,
    pub credit_limit: String,
    pub freeze_amount: String,
    pub arrears_balance: String,
    pub currency: String,
    pub account_id: String,
    #[serde(default)]
    pub month_bill_period: String,
    #[serde(default)]
    pub month_ark_payable: Option<String>,
    #[serde(default)]
    pub month_total_payable: Option<String>,
    pub fetched_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageStore {
    pub version: u32,
    #[serde(default)]
    pub totals: HashMap<String, ProfileUsageTotals>,
    #[serde(default)]
    pub records: Vec<UsageRecord>,
    #[serde(default)]
    pub balance_cache: HashMap<String, CachedVolcBalance>,
    #[serde(default)]
    pub updated_at: i64,
}

impl Default for UsageStore {
    fn default() -> Self {
        Self {
            version: 1,
            totals: HashMap::new(),
            records: Vec::new(),
            balance_cache: HashMap::new(),
            updated_at: 0,
        }
    }
}

fn load_usage_store_unlocked(paths: &AppPaths) -> UsageStore {
    let Some(val) = read_json_safe(&paths.usage_path) else {
        return UsageStore::default();
    };
    serde_json::from_value(val).unwrap_or_default()
}

fn save_usage_store_unlocked(paths: &AppPaths, store: &mut UsageStore) -> Result<(), String> {
    store.version = 1;
    store.updated_at = now_ms();
    atomic_write_json(&paths.usage_path, store)
}

pub fn record_generation_usage(paths: &AppPaths, mut record: UsageRecord) {
    let _guard = lock_usage();
    let mut store = load_usage_store_unlocked(paths);
    record.estimated_cost = round4(record.estimated_cost.max(0.0));

    let entry = store.totals.entry(record.profile_id.clone()).or_default();
    entry.total_requests = entry.total_requests.saturating_add(1);
    if record.ok {
        entry.success_requests = entry.success_requests.saturating_add(1);
        entry.total_images = entry.total_images.saturating_add(record.generated_images);
        entry.total_output_tokens = entry
            .total_output_tokens
            .saturating_add(record.output_tokens);
        entry.total_tokens = entry.total_tokens.saturating_add(record.total_tokens);
        entry.total_estimated_cost = round4(entry.total_estimated_cost + record.estimated_cost);
    } else {
        entry.failed_requests = entry.failed_requests.saturating_add(1);
    }
    entry.last_used_at = entry.last_used_at.max(record.created_at);

    store.records.insert(0, record);
    if store.records.len() > MAX_USAGE_RECORDS {
        store.records.truncate(MAX_USAGE_RECORDS);
    }

    let _ = save_usage_store_unlocked(paths, &mut store);
}

pub fn reset_usage_stats(paths: &AppPaths, profile_id: &str) -> Result<(), String> {
    let _guard = lock_usage();
    let mut store = load_usage_store_unlocked(paths);
    let pid = profile_id.trim();
    if pid.is_empty() || pid == "all" {
        store.totals.clear();
        store.records.clear();
    } else {
        store.totals.remove(pid);
        store.records.retain(|r| r.profile_id != pid);
    }
    save_usage_store_unlocked(paths, &mut store)
}

fn cache_volc_balance(paths: &AppPaths, profile_id: &str, bal: &CachedVolcBalance) {
    if profile_id.trim().is_empty() {
        return;
    }
    let _guard = lock_usage();
    let mut store = load_usage_store_unlocked(paths);
    store
        .balance_cache
        .insert(profile_id.to_string(), bal.clone());
    let _ = save_usage_store_unlocked(paths, &mut store);
}

fn get_cached_volc_balance(paths: &AppPaths, profile_id: &str) -> Option<CachedVolcBalance> {
    if profile_id.trim().is_empty() {
        return None;
    }
    let _guard = lock_usage();
    let store = load_usage_store_unlocked(paths);
    store.balance_cache.get(profile_id).cloned()
}

#[derive(Default, Clone)]
struct BucketStats {
    requests: u64,
    success: u64,
    failed: u64,
    images: u64,
    output_tokens: u64,
    tokens: u64,
    estimated_cost: f64,
}

impl BucketStats {
    fn add_record(&mut self, r: &UsageRecord) {
        self.requests += 1;
        if r.ok {
            self.success += 1;
            self.images += r.generated_images;
            self.output_tokens += r.output_tokens;
            self.tokens += r.total_tokens;
            self.estimated_cost = round4(self.estimated_cost + r.estimated_cost);
        } else {
            self.failed += 1;
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "requests": self.requests,
            "success": self.success,
            "failed": self.failed,
            "images": self.images,
            "outputTokens": self.output_tokens,
            "tokens": self.tokens,
            "estimatedCost": round2(self.estimated_cost),
        })
    }
}

fn local_day_and_month_starts_ms() -> (i64, i64) {
    let now = Local::now();
    let day_start = Local
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let month_start = Local
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    (day_start, month_start)
}

pub fn build_usage_summary(
    paths: &AppPaths,
    profiles_store: &ApiProfilesStore,
    filter_profile_id: Option<&str>,
) -> Value {
    let store = {
        let _guard = lock_usage();
        load_usage_store_unlocked(paths)
    };

    let (day_start, month_start) = local_day_and_month_starts_ms();

    let mut today_by_profile: HashMap<String, BucketStats> = HashMap::new();
    let mut month_by_profile: HashMap<String, BucketStats> = HashMap::new();
    let mut overall_today = BucketStats::default();
    let mut overall_month = BucketStats::default();

    for r in &store.records {
        if r.created_at >= day_start {
            today_by_profile
                .entry(r.profile_id.clone())
                .or_default()
                .add_record(r);
            overall_today.add_record(r);
        }
        if r.created_at >= month_start {
            month_by_profile
                .entry(r.profile_id.clone())
                .or_default()
                .add_record(r);
            overall_month.add_record(r);
        }
    }

    let mut overall_total = ProfileUsageTotals::default();
    for t in store.totals.values() {
        overall_total.total_requests += t.total_requests;
        overall_total.success_requests += t.success_requests;
        overall_total.failed_requests += t.failed_requests;
        overall_total.total_images += t.total_images;
        overall_total.total_output_tokens += t.total_output_tokens;
        overall_total.total_tokens += t.total_tokens;
        overall_total.total_estimated_cost =
            round4(overall_total.total_estimated_cost + t.total_estimated_cost);
        overall_total.last_used_at = overall_total.last_used_at.max(t.last_used_at);
    }

    let mut profiles_map = serde_json::Map::new();
    for p in &profiles_store.profiles {
        let today = today_by_profile.get(&p.id).cloned().unwrap_or_default();
        let month = month_by_profile.get(&p.id).cloned().unwrap_or_default();
        let total = store.totals.get(&p.id).cloned().unwrap_or_default();
        let balance = if profile_has_volc_creds(p) {
            store.balance_cache.get(&p.id).cloned()
        } else {
            None
        };

        let remaining_budget = if p.budget_limit > 0.0 {
            Some(round2(
                (p.budget_limit - total.total_estimated_cost).max(0.0),
            ))
        } else {
            None
        };
        let budget_used_pct = if p.budget_limit > 0.0 {
            Some(round2(
                ((total.total_estimated_cost / p.budget_limit) * 100.0).min(999.0),
            ))
        } else {
            None
        };

        profiles_map.insert(
            p.id.clone(),
            json!({
                "profileId": p.id,
                "profileName": p.name,
                "model": p.model,
                "hasVolcCreds": profile_has_volc_creds(p),
                "unitPrice": p.unit_price,
                "budgetLimit": p.budget_limit,
                "remainingBudget": remaining_budget,
                "budgetUsedPct": budget_used_pct,
                "today": today.to_json(),
                "month": month.to_json(),
                "total": {
                    "requests": total.total_requests,
                    "success": total.success_requests,
                    "failed": total.failed_requests,
                    "images": total.total_images,
                    "outputTokens": total.total_output_tokens,
                    "tokens": total.total_tokens,
                    "estimatedCost": round2(total.total_estimated_cost),
                    "lastUsedAt": total.last_used_at,
                },
                "balance": balance,
            }),
        );
    }

    let filter = filter_profile_id
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "all");
    let recent_records: Vec<&UsageRecord> = store
        .records
        .iter()
        .filter(|r| match filter {
            Some(pid) => r.profile_id == pid,
            None => true,
        })
        .take(50)
        .collect();

    json!({
        "activeProfileId": profiles_store.active_profile_id,
        "profiles": profiles_map,
        "overall": {
            "today": overall_today.to_json(),
            "month": overall_month.to_json(),
            "total": {
                "requests": overall_total.total_requests,
                "success": overall_total.success_requests,
                "failed": overall_total.failed_requests,
                "images": overall_total.total_images,
                "outputTokens": overall_total.total_output_tokens,
                "tokens": overall_total.total_tokens,
                "estimatedCost": round2(overall_total.total_estimated_cost),
                "lastUsedAt": overall_total.last_used_at,
            }
        },
        "records": recent_records,
        "updatedAt": store.updated_at,
    })
}

// ---------- 火山引擎 OpenAPI V4 签名与费用中心余额查询 ----------

fn rfc3986_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{:02X}", b));
        }
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

/// 火山引擎 OpenAPI V4 签名（GET 空请求体）
/// 返回 `(full_url, content_sha256, authorization_header)`
pub fn sign_volc_v4_get(
    ak: &str,
    sk: &str,
    host: &str,
    region: &str,
    service: &str,
    query_params: &[(&str, &str)],
    x_date: &str,
) -> (String, String, String) {
    let mut encoded_pairs: Vec<(String, String)> = query_params
        .iter()
        .map(|(k, v)| (rfc3986_encode(k), rfc3986_encode(v)))
        .collect();
    encoded_pairs.sort();
    let canonical_query = encoded_pairs
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join("&");

    let content_sha256 = sha256_hex(b"");
    let canonical_headers = format!(
        "host:{}\nx-content-sha256:{}\nx-date:{}\n",
        host, content_sha256, x_date
    );
    let signed_headers = "host;x-content-sha256;x-date";
    let canonical_request = format!(
        "GET\n/\n{}\n{}\n{}\n{}",
        canonical_query, canonical_headers, signed_headers, content_sha256
    );

    let short_date = &x_date[..8];
    let credential_scope = format!("{}/{}/{}/request", short_date, region, service);
    let string_to_sign = format!(
        "HMAC-SHA256\n{}\n{}\n{}",
        x_date,
        credential_scope,
        sha256_hex(canonical_request.as_bytes())
    );

    // 火山引擎 OpenAPI V4 直接使用 SK 原始 UTF-8 字节派生 kDate -> kRegion -> kService -> kSigning
    let k_date = hmac_sha256(sk.as_bytes(), short_date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        ak, credential_scope, signed_headers, signature
    );
    let url = format!("https://{}/?{}", host, canonical_query);
    (url, content_sha256, authorization)
}

fn json_val_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn scrub_secrets(text: &str, ak: &str, sk: &str) -> String {
    let mut s = text.to_string();
    if !sk.is_empty() {
        s = s.replace(sk, "••••");
    }
    if !ak.is_empty() {
        s = s.replace(ak, "••••");
    }
    truncate_chars(&s, 280)
}

async fn call_volc_billing_get(
    client: &reqwest::Client,
    ak: &str,
    sk: &str,
    params: &[(&str, &str)],
    timeout: Duration,
) -> Result<(u16, Value), String> {
    let x_date = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let (url, content_sha256, authorization) = sign_volc_v4_get(
        ak,
        sk,
        VOLC_BILLING_HOST,
        VOLC_BILLING_REGION,
        VOLC_BILLING_SERVICE,
        params,
        &x_date,
    );

    let resp = client
        .get(&url)
        .timeout(timeout)
        .header("Host", VOLC_BILLING_HOST)
        .header("X-Date", &x_date)
        .header("X-Content-Sha256", &content_sha256)
        .header("Authorization", &authorization)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "连接火山引擎费用中心超时，请检查网络或代理设置。".to_string()
            } else {
                "无法连接火山引擎费用中心（open.volcengineapi.com），请检查网络或代理设置。"
                    .to_string()
            }
        })?;

    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}));
    Ok((status, parsed))
}

fn format_volc_error(status: u16, parsed: &Value, ak: &str, sk: &str) -> String {
    let err_obj = parsed.get("ResponseMetadata").and_then(|m| m.get("Error"));
    let code = err_obj
        .and_then(|e| e.get("Code"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let raw_msg = err_obj
        .and_then(|e| e.get("Message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let safe_msg = scrub_secrets(raw_msg, ak, sk);

    let code_lower = code.to_ascii_lowercase();
    if code_lower.contains("signature")
        || code_lower.contains("accesskey")
        || code_lower.contains("credential")
        || code_lower.contains("invalidtoken")
    {
        return format!(
            "火山引擎 AK/SK 鉴权失败（{}），请检查是否填写正确（注意：这里填 IAM 子账号 AK/SK，不是方舟推理 API Key）。",
            if code.is_empty() {
                format!("HTTP {}", status)
            } else {
                code.to_string()
            }
        );
    }
    if code_lower.contains("accessdenied")
        || code_lower.contains("unauthorized")
        || code_lower.contains("forbidden")
        || status == 403
    {
        return "IAM 子账号无费用查询权限（AccessDenied），请在火山引擎访问控制授予只读权限 billing:QueryBalanceAcct。"
            .to_string();
    }

    if !code.is_empty() && !safe_msg.is_empty() {
        format!("火山费用中心返回错误（{}）：{}", code, safe_msg)
    } else if !safe_msg.is_empty() {
        format!("火山费用中心返回错误（HTTP {}）：{}", status, safe_msg)
    } else {
        format!("火山费用中心查询失败（HTTP {}）。", status)
    }
}

async fn fetch_volc_month_bill_best_effort(
    client: &reqwest::Client,
    ak: &str,
    sk: &str,
) -> (String, Option<String>, Option<String>) {
    let period = Local::now().format("%Y-%m").to_string();
    let params = [
        ("Action", "ListBillOverviewByProd"),
        ("Version", VOLC_BILLING_VERSION),
        ("BillPeriod", period.as_str()),
        ("Limit", "100"),
        ("Offset", "0"),
        ("IgnoreZero", "1"),
    ];
    let Ok((status, parsed)) =
        call_volc_billing_get(client, ak, sk, &params, Duration::from_secs(6)).await
    else {
        return (period, None, None);
    };
    if !(200..300).contains(&status) {
        return (period, None, None);
    }
    if parsed
        .get("ResponseMetadata")
        .and_then(|m| m.get("Error"))
        .is_some()
    {
        return (period, None, None);
    }
    let Some(list) = parsed
        .get("Result")
        .and_then(|r| r.get("List"))
        .and_then(|l| l.as_array())
    else {
        return (period, None, None);
    };

    let mut total_payable = 0.0_f64;
    let mut ark_payable = 0.0_f64;
    let mut has_ark = false;

    for item in list {
        let amt = json_val_to_string(
            item.get("PayableAmount")
                .or_else(|| item.get("PreferentialBillAmount"))
                .or_else(|| item.get("OriginalBillAmount")),
        )
        .parse::<f64>()
        .unwrap_or(0.0);
        if amt.is_finite() {
            total_payable += amt;
        }

        let prod = json_val_to_string(item.get("Product")).to_ascii_lowercase();
        let prod_zh = json_val_to_string(item.get("ProductZh")).to_ascii_lowercase();
        let biz = json_val_to_string(item.get("BusinessMode")).to_ascii_lowercase();
        if prod.contains("ark")
            || prod.contains("maas")
            || prod.contains("seedream")
            || prod_zh.contains("方舟")
            || prod_zh.contains("大模型")
            || biz.contains("ark")
        {
            has_ark = true;
            if amt.is_finite() {
                ark_payable += amt;
            }
        }
    }

    let total_str = Some(format!("{:.2}", round2(total_payable)));
    let ark_str = if has_ark {
        Some(format!("{:.2}", round2(ark_payable)))
    } else {
        None
    };
    (period, ark_str, total_str)
}

pub async fn query_volc_balance(client: &reqwest::Client, paths: &AppPaths, body: &Value) -> Value {
    let raw_profile_id = body
        .get("profileId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let force = body.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let custom_ak = body
        .get("volcAk")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let custom_sk = body
        .get("volcSk")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let profiles_store = load_api_profiles(paths);
    let matched_profile = if !raw_profile_id.is_empty() {
        profiles_store
            .profiles
            .iter()
            .find(|p| p.id == raw_profile_id)
            .cloned()
    } else if custom_ak.is_empty() && custom_sk.is_empty() {
        get_active_profile(&profiles_store).cloned()
    } else {
        None
    };

    let using_custom = !custom_ak.is_empty() || !custom_sk.is_empty();
    let ak = if !custom_ak.is_empty() {
        custom_ak
    } else {
        matched_profile
            .as_ref()
            .map(|p| p.volc_ak.trim().to_string())
            .unwrap_or_default()
    };
    let sk = if !custom_sk.is_empty() {
        custom_sk
    } else {
        matched_profile
            .as_ref()
            .map(|p| p.volc_sk.trim().to_string())
            .unwrap_or_default()
    };
    let target_profile_id = matched_profile
        .as_ref()
        .map(|p| p.id.clone())
        .unwrap_or_default();

    if ak.is_empty() || sk.is_empty() {
        return json!({
            "ok": false,
            "configured": false,
            "latencyMs": 0,
            "message": "尚未配置火山引擎 IAM AK / SK，无法在线查询云账户余额（可在「API 管理 → 编辑配置」中选填）。"
        });
    }

    // 非强制刷新且非表单临时测试时，命中 30 秒缓存直接返回
    if !force && !using_custom && !target_profile_id.is_empty() {
        if let Some(cached) = get_cached_volc_balance(paths, &target_profile_id) {
            if now_ms() - cached.fetched_at < BALANCE_CACHE_TTL_MS {
                return json!({
                    "ok": true,
                    "configured": true,
                    "cached": true,
                    "latencyMs": 0,
                    "profileId": target_profile_id,
                    "balance": cached,
                    "message": format!("已读取缓存余额：可用 {} {}", cached.available_balance, cached.currency),
                });
            }
        }
    }

    let started = Instant::now();
    let params = [
        ("Action", "QueryBalanceAcct"),
        ("Version", VOLC_BILLING_VERSION),
    ];

    let (status, parsed) =
        match call_volc_billing_get(client, &ak, &sk, &params, Duration::from_secs(12)).await {
            Ok(v) => v,
            Err(msg) => {
                return json!({
                    "ok": false,
                    "configured": true,
                    "latencyMs": started.elapsed().as_millis() as u64,
                    "profileId": target_profile_id,
                    "message": msg,
                });
            }
        };

    let ms = started.elapsed().as_millis() as u64;
    let has_err = !(200..300).contains(&status)
        || parsed
            .get("ResponseMetadata")
            .and_then(|m| m.get("Error"))
            .is_some();

    if has_err {
        return json!({
            "ok": false,
            "configured": true,
            "status": status,
            "latencyMs": ms,
            "profileId": target_profile_id,
            "message": format_volc_error(status, &parsed, &ak, &sk),
        });
    }

    let result = parsed.get("Result").unwrap_or(&Value::Null);
    let available = {
        let s = json_val_to_string(result.get("AvailableBalance"));
        if s.is_empty() {
            "0.00".to_string()
        } else {
            s
        }
    };
    let cash = {
        let s = json_val_to_string(result.get("CashBalance"));
        if s.is_empty() {
            "0.00".to_string()
        } else {
            s
        }
    };
    let credit = {
        let s = json_val_to_string(result.get("CreditLimit"));
        if s.is_empty() {
            "0.00".to_string()
        } else {
            s
        }
    };
    let freeze = {
        let s = json_val_to_string(result.get("FreezeAmount"));
        if s.is_empty() {
            "0.00".to_string()
        } else {
            s
        }
    };
    let arrears = {
        let s = json_val_to_string(
            result
                .get("ArrearsBalance")
                .or_else(|| result.get("ArrearsAmount")),
        );
        if s.is_empty() {
            "0.00".to_string()
        } else {
            s
        }
    };
    let currency = {
        let s = json_val_to_string(result.get("Currency"));
        if s.is_empty() {
            "CNY".to_string()
        } else {
            s
        }
    };
    let account_id = json_val_to_string(result.get("AccountID"));

    // 可选增强：尝试拉取本月账单消费（若子账号仅授权 QueryBalanceAcct，会自动静默跳过）
    let (month_bill_period, month_ark_payable, month_total_payable) =
        fetch_volc_month_bill_best_effort(client, &ak, &sk).await;

    let balance = CachedVolcBalance {
        available_balance: available.clone(),
        cash_balance: cash,
        credit_limit: credit,
        freeze_amount: freeze,
        arrears_balance: arrears,
        currency: currency.clone(),
        account_id,
        month_bill_period,
        month_ark_payable,
        month_total_payable,
        fetched_at: now_ms(),
    };

    // 仅当查询的是已保存配置（非表单临时不同凭据）时更新缓存
    let should_cache = !target_profile_id.is_empty()
        && matched_profile
            .as_ref()
            .map(|p| p.volc_ak.trim() == ak && p.volc_sk.trim() == sk)
            .unwrap_or(false);
    if should_cache {
        cache_volc_balance(paths, &target_profile_id, &balance);
    }

    let total_ms = started.elapsed().as_millis() as u64;
    let symbol = if currency == "USD" { "$" } else { "¥" };
    json!({
        "ok": true,
        "configured": true,
        "cached": false,
        "latencyMs": total_ms,
        "profileId": target_profile_id,
        "balance": balance,
        "message": format!("余额查询成功：可用余额 {}{} {}（耗时 {} ms）", symbol, available, currency, total_ms),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc3986_encode() {
        assert_eq!(rfc3986_encode("QueryBalanceAcct"), "QueryBalanceAcct");
        assert_eq!(rfc3986_encode("2022-01-01"), "2022-01-01");
        assert_eq!(rfc3986_encode("a b/c+d"), "a%20b%2Fc%2Bd");
    }

    #[test]
    fn test_volc_v4_signing_deterministic() {
        let (url, body_hash, auth) = sign_volc_v4_get(
            "AKLTtest123",
            "SKtest456==",
            "open.volcengineapi.com",
            "cn-beijing",
            "billing",
            &[("Version", "2022-01-01"), ("Action", "QueryBalanceAcct")],
            "20261222T080000Z",
        );
        assert_eq!(
            url,
            "https://open.volcengineapi.com/?Action=QueryBalanceAcct&Version=2022-01-01"
        );
        assert_eq!(
            body_hash,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert!(auth.starts_with(
            "HMAC-SHA256 Credential=AKLTtest123/20261222/cn-beijing/billing/request, SignedHeaders=host;x-content-sha256;x-date, Signature="
        ));
        // 64 hex chars for SHA-256 signature
        let sig = auth.rsplit("Signature=").next().unwrap_or("");
        assert_eq!(sig.len(), 64);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
