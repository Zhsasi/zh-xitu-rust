use crate::{
    annotate::MarkItem,
    config::*,
    imaging::*,
    usage::{self, UsageRecord},
    workspace::*,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub smart: bool,
    pub initial: usize,
    pub max: usize,
    pub ipm: usize,
    pub dark: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            smart: true,
            initial: 5,
            max: 15,
            ipm: 45,
            dark: true,
        }
    }
}
impl Limits {
    pub fn normalize(&mut self) {
        self.max = self.max.clamp(1, 50);
        self.initial = self.initial.clamp(1, self.max);
        self.ipm = self.ipm.clamp(1, 600)
    }
}
pub struct Gate {
    pub limit: usize,
    pub sent: VecDeque<Instant>,
    pub until: Instant,
    wins: usize,
}
impl Gate {
    pub fn new(cfg: &Limits) -> Self {
        Self {
            limit: cfg.initial,
            sent: VecDeque::new(),
            until: Instant::now(),
            wins: 0,
        }
    }
    pub fn ready(&mut self, now: Instant, cfg: &Limits, active: usize) -> bool {
        while self
            .sent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= Duration::from_secs(60))
        {
            self.sent.pop_front();
        }
        active < self.limit
            && now >= self.until
            && self.sent.len() < cfg.ipm
            && self.sent.back().is_none_or(|at| {
                now.saturating_duration_since(*at)
                    >= Duration::from_millis(60000u64.div_ceil(cfg.ipm as u64))
            })
    }
    pub fn finish(&mut self, cfg: &Limits, status: u16, retry: u64) {
        if status == 429 {
            self.until = self
                .until
                .max(Instant::now() + Duration::from_secs(retry.clamp(5, 3600)));
            self.wins = 0;
            if cfg.smart {
                self.limit = (self.limit / 2).max(1)
            }
        } else if status == 200 && cfg.smart && Instant::now() >= self.until {
            self.wins += 1;
            if self.wins >= self.limit.max(4) {
                self.limit = (self.limit + 1).min(cfg.max);
                self.wins = 0
            }
        } else {
            self.wins = 0
        }
    }
}
pub fn endpoint(s: &str) -> Result<(), String> {
    let u = reqwest::Url::parse(s.trim()).map_err(|_| "无效接口地址")?;
    if u.scheme() == "https"
        || (u.scheme() == "http"
            && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
    {
        Ok(())
    } else {
        Err("远程接口须使用 HTTPS（本机允许 HTTP）".into())
    }
}
pub async fn probe(c: &reqwest::Client, p: &ApiProfile) -> Result<String, String> {
    endpoint(&p.endpoint)?;
    let root = p
        .endpoint
        .trim_end_matches('/')
        .strip_suffix("/images/generations")
        .ok_or("仅支持检测以 /images/generations 结尾的接口")?;
    let r = c
        .get(format!("{root}/models"))
        .bearer_auth(p.api_key.trim())
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|_| "无法连接服务")?;
    if r.status().is_success() {
        Ok("模型列表可访问，未提交生图".into())
    } else {
        Err(format!(
            "模型列表返回 {}，请核对密钥或服务商支持情况",
            r.status()
        ))
    }
}
#[derive(Clone)]
pub struct JobRef {
    pub asset_id: String,
    pub marks: Vec<MarkItem>,
}
#[derive(Clone)]
pub struct Job {
    pub id: String,
    pub prompt: String,
    pub refs: Vec<JobRef>,
    pub size: String,
    pub version: u32,
    pub api: ApiProfile,
}
impl Job {
    pub fn new(t: &TaskItem, size: &str, api: ApiProfile) -> Self {
        Self {
            id: t.id.clone(),
            prompt: t.prompt.trim().into(),
            refs: std::iter::once(JobRef {
                asset_id: t.src_asset_id.clone(),
                marks: t.marks.clone(),
            })
            .chain(t.extra_refs.iter().map(|r| JobRef {
                asset_id: r.asset_id.clone(),
                marks: r.marks.clone(),
            }))
            .collect(),
            size: size.into(),
            version: t.next_version,
            api,
        }
    }
}
pub struct Outcome {
    pub result: Result<HistoryItem, String>,
    pub status: u16,
    pub retry: u64,
    pub elapsed: u64,
}
#[derive(Deserialize)]
struct Output<'a> {
    #[serde(borrow)]
    data: Option<Vec<Picture<'a>>>,
    usage: Option<Value>,
    error: Option<Value>,
}
#[derive(Deserialize)]
struct Picture<'a> {
    #[serde(borrow)]
    b64_json: Option<std::borrow::Cow<'a, str>>,
    error: Option<Value>,
}
fn detail(v: &Value, key: &str) -> String {
    let msg = v["message"]
        .as_str()
        .or(v["code"].as_str())
        .unwrap_or("未返回图片");
    truncate_chars(&msg.replace(key, "***"), 200)
}
fn store(p: &AppPaths, j: &Job, bytes: &[u8]) -> Result<(HistoryItem, u64, u64), String> {
    let v: Output =
        serde_json::from_slice(bytes).map_err(|_| "返回格式异常，未重试，请先核对用量")?;
    if let Some(e) = v.error {
        return Err(detail(&e, &j.api.api_key));
    }
    let pic = v
        .data
        .and_then(|a| a.into_iter().next())
        .ok_or("服务未返回图片")?;
    if let Some(e) = pic.error {
        return Err(detail(&e, &j.api.api_key));
    }
    let raw = pic
        .b64_json
        .ok_or("未收到 b64_json，请确认服务支持 PNG Base64 输出")?;
    let png = STANDARD
        .decode(raw.trim())
        .map_err(|_| "成图解码失败，请先核对用量")?;
    if image::guess_format(&png).ok() != Some(image::ImageFormat::Png) {
        return Err("服务未返回 PNG 格式".into());
    }
    let (w, h) =
        image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(err)?;
    if w == 0 || h == 0 || w as u64 * h as u64 > 36_000_000 {
        return Err("成图尺寸异常".into());
    }
    // Reject truncated server responses before committing a new history version.
    let mut decoder =
        image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(320 << 20);
    decoder.limits(limits);
    decoder
        .decode()
        .map_err(|_| "成图 PNG 已损坏，未重试，请核对用量")?;
    let asset_id = format!("{}.png", uid());
    atomic_write_bytes(&p.workspace_assets_dir.join(&asset_id), &png)?;
    let u = v.usage.unwrap_or_default();
    let tokens = u["output_tokens"].as_u64().unwrap_or(0);
    Ok((
        HistoryItem {
            id: uid(),
            version: j.version,
            asset_id,
            prompt: j.prompt.clone(),
            size: j.size.clone(),
            ref_count: j.refs.len(),
            created_at: now_ms(),
        },
        tokens,
        u["total_tokens"].as_u64().unwrap_or(tokens),
    ))
}
pub async fn send(c: reqwest::Client, p: AppPaths, j: Job, body: Vec<u8>) -> Outcome {
    let start = Instant::now();
    let mut status = 0;
    let mut retry = 15;
    let mut out = 0;
    let mut total = 0;
    let result = async {
        endpoint(&j.api.endpoint)?;
        let mut resp = c
            .post(&j.api.endpoint)
            .bearer_auth(j.api.api_key.trim())
            .timeout(Duration::from_secs(j.api.timeout_sec.clamp(15, 600)))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "等待超时，请核对用量，未自动重发"
                } else {
                    "连接失败，请检查网络并核对用量"
                }
            })?;
        status = resp.status().as_u16();
        retry = resp
            .headers()
            .get("retry-after")
            .and_then(|s| s.to_str().ok()?.parse().ok())
            .unwrap_or(15);
        let mut bytes = vec![];
        let max = if resp.status().is_success() {
            96 << 20
        } else {
            256 << 10
        };
        while let Some(chunk) = resp.chunk().await.map_err(|_| "响应中断，请核对用量")? {
            if bytes.len() + chunk.len() > max {
                return Err("响应过大，请核对用量".into());
            }
            bytes.extend_from_slice(&chunk)
        }
        if !resp.status().is_success() {
            let v = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
            return Err(format!(
                "HTTP {status} · {}",
                detail(&v["error"], &j.api.api_key)
            ));
        }
        let pp = p.clone();
        let jj = j.clone();
        let (h, a, b) = tokio::task::spawn_blocking(move || store(&pp, &jj, &bytes))
            .await
            .map_err(err)??;
        out = a;
        total = b;
        Ok(h)
    }
    .await;
    if result.is_err() && (200..300).contains(&status) {
        status = 0
    }
    let elapsed = start.elapsed().as_millis() as u64;
    let ok = result.is_ok();
    let rec = UsageRecord {
        id: uid(),
        profile_id: j.api.id,
        profile_name: j.api.name,
        model: j.api.model,
        size: j.size,
        ref_count: j.refs.len(),
        ok,
        generated_images: ok as u64,
        output_tokens: out,
        total_tokens: total,
        estimated_cost: if ok { j.api.unit_price } else { 0. },
        duration_ms: elapsed,
        created_at: now_ms(),
        error_code: if ok {
            String::new()
        } else {
            format!("HTTP_{status}")
        },
    };
    let _ = tokio::task::spawn_blocking(move || usage::record_generation_usage(&p, rec)).await;
    Outcome {
        result,
        status,
        retry,
        elapsed,
    }
}
