#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod annotate;
mod config;
mod imaging;
mod native;
mod relay;
#[cfg(test)]
mod tests;
mod ui;
mod usage;
mod workspace;
use config::*;
use eframe::egui::{self, Context};
use imaging::*;
use relay::*;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use workspace::*;
fn alert(text: &str) {
    rfd::MessageDialog::new()
        .set_title("ZH 洗图工具 · Native")
        .set_description(text)
        .show();
}
fn confirm(text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title("ZH 洗图工具 · 请确认")
        .set_description(text)
        .set_buttons(rfd::MessageButtons::OkCancel)
        .show()
        == rfd::MessageDialogResult::Ok
}
fn main() {
    let p = AppPaths::resolve();
    if let Err(e) = fs::create_dir_all(&p.workspace_assets_dir) {
        alert(&format!("无法创建数据目录：{e}"));
        return;
    }
    let check = std::env::args_os().any(|s| s == "--preview-test")
        && std::env::var_os("ZHXITU_NATIVE_DATA_DIR").is_some_and(|dir| !dir.is_empty());
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::{Foundation::*, System::Threading::CreateMutexW};
    let hash = Sha256::digest(
        p.data_dir
            .canonicalize()
            .unwrap_or_else(|_| p.data_dir.clone())
            .to_string_lossy()
            .to_lowercase()
            .as_bytes(),
    );
    let name: Vec<_> = format!("Local\\ZHNative-{}\0", hex::encode(hash))
        .encode_utf16()
        .collect();
    // Keep the kernel handle until the UI exits. Each independent data directory gets its own lock.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        alert("此工作区正在使用或无法锁定，请在已有窗口中打开项目。");
        return;
    }
    let mut opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280., 820.])
            .with_min_inner_size([940., 660.])
            .with_visible(!check)
            .with_drag_and_drop(true)
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../icon.png")).unwrap()),
        ..Default::default()
    };
    // Avoid probing OpenGL at startup: older Intel ig9icd64 drivers can crash
    // during enumeration, before wgpu gets to select a rendering adapter.
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    if std::env::args_os().any(|a| a == "--software") {
        setup.native_adapter_selector = Some(std::sync::Arc::new(|list, surf| {
            list.iter()
                .find(|a| {
                    a.get_info().device_type == wgpu::DeviceType::Cpu
                        && surf.is_none_or(|s| a.is_surface_supported(s))
                })
                .cloned()
                .ok_or_else(|| "未找到 DirectX 软件适配器".into())
        }));
    }
    opts.wgpu_options.wgpu_setup = setup.into();
    let report = p.data_dir.join("startup-error.txt");
    let res = eframe::run_native(
        "ZH 洗图工具 2.0 · Native",
        opts,
        Box::new(move |cc| {
            let mut app = App::new(p, &cc.egui_ctx, check).map_err(std::io::Error::other)?;
            if !native::install(cc) {
                app.status = "快捷键初始化失败，可使用粘贴按钮".into();
            }
            native::title_theme(cc, app.cfg.dark);
            if check {
                match std::env::var("ZHXITU_TEST_PANEL").as_deref() {
                    Ok("api") => app.show_api(),
                    Ok("settings") => app.panel = Some(Panel::Settings),
                    Ok("delete" | "delete-light") if !app.st.tasks.is_empty() => {
                        app.confirm_dialog = Some(ui::ConfirmRequest::selected(&app.st.tasks, 0));
                    }
                    Ok("delete-history") if app.st.tasks.iter().any(|t| !t.history.is_empty()) => {
                        let i = app
                            .st
                            .tasks
                            .iter()
                            .position(|t| !t.history.is_empty())
                            .unwrap();
                        app.panel = Some(Panel::Inspector(i));
                        app.confirm_dialog = Some(ui::ConfirmRequest::history(&app.st.tasks[i], 0));
                    }
                    Ok("inspect") if !app.st.tasks.is_empty() => {
                        app.panel = Some(Panel::Inspector(0))
                    }
                    Ok("annotate") if !app.st.tasks.is_empty() => {
                        app.open_annotator(0, 0, ui::ReturnView::None)
                    }
                    _ => {}
                }
            }
            Ok(Box::new(app))
        }),
    );
    unsafe {
        CloseHandle(handle);
    }
    if let Err(e) = res {
        let _ = fs::write(report, e.to_string());
        if !check {
            alert(&format!("启动失败：{e}\n显卡兼容问题可尝试 --software。"))
        }
    }
}
#[derive(PartialEq, Clone, Copy)]
enum Panel {
    Api,
    Settings,
    Templates,
    Usage,
    Inspector(usize),
    Recent,
}
#[derive(Clone, Copy)]
enum Import {
    Each,
    Refs(Option<usize>),
}
#[derive(Debug, PartialEq)]
enum PasteTarget {
    Main,
    Refs(Option<usize>),
}
// Snapshot checked task IDs before the clipboard worker starts, never list indices.
enum PastePlan {
    Main,
    Refs(std::collections::HashSet<String>),
}
enum Event {
    Pasted(PastePlan, Result<ClipImport, String>),
    Disk(Result<WorkspaceState, String>, bool),
    Imported(Import, Vec<ExtraRef>, Vec<String>),
    Export(Result<usize, String>),
    Prepared(Box<Job>, Result<Vec<u8>, String>),
    Complete(String, Outcome),
    Note(String),
}
#[derive(Clone)]
struct Notify(Sender<Event>, Context);
impl Notify {
    fn post(&self, e: Event) {
        let _ = self.0.send(e);
        self.1.request_repaint()
    }
}
struct App {
    p: AppPaths,
    st: WorkspaceState,
    api: ApiProfilesStore,
    draft: ApiProfilesStore,
    selected: usize,
    templates: Vec<PromptTemplate>,
    template_name: String,
    stats: Value,
    recent: Vec<Value>,
    cfg: Limits,
    edit_cfg: Limits,
    gate: Gate,
    paused: bool,
    preparing: bool,
    prepared: Option<(Box<Job>, Vec<u8>)>,
    active: usize,
    avg: (u64, u64),
    rt: tokio::runtime::Runtime,
    client: reqwest::Client,
    tx: Notify,
    rx: Receiver<Event>,
    cache: Cache,
    panel: Option<Panel>,
    annotator: Option<ui::AnnotatorState>,
    confirm_dialog: Option<ui::ConfirmRequest>,
    status: String,
    busy: bool,
    pasting: bool,
    reveal_last: bool,
    autosave: Option<Instant>,
    filter: usize,
    preview: Option<(usize, Option<String>)>,
    wheel: ui::Wheel,
    zoom: f32,
    pan: egui::Vec2,
    check: bool,
    frames: usize,
    errors: Vec<String>,
}
impl App {
    fn new(p: AppPaths, ctx: &Context, check: bool) -> Result<Self, String> {
        let mut st = match restore(&p) {
            Ok(st) => st,
            Err(e) => {
                if check
                    || !confirm(&format!(
                        "{e}\n是否将暂存状态备份到独立文件并启动空白工作区？不会清理图片。"
                    ))
                {
                    return Err(e);
                }
                let backup = p.data_dir.join(format!("state-backup-{}.json", uid()));
                fs::rename(&p.workspace_state_path, backup).map_err(err)?;
                empty_workspace_state()
            }
        };
        let api = match try_load(&p) {
            Ok(a) => a,
            Err(e) => {
                if check || !confirm(&format!("{e}\n要备份原密钥文件并以无配置模式启动吗？"))
                {
                    return Err(e);
                }
                fs::rename(
                    &p.profiles_path,
                    p.data_dir.join(format!("api-backup-{}.dpapi", uid())),
                )
                .map_err(err)?;
                sanitize_profiles(&Value::Null, None)
            }
        };
        let mut cfg: Limits = read_json_safe(&p.data_dir.join("settings.json"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        cfg.normalize();
        ui::style(ctx, cfg.dark);
        let templates =
            serde_json::from_value(read_templates_file(&p)["templates"].take()).unwrap_or_default();
        let recent = read_recent_projects(&p);
        let queued = st.tasks.iter().any(|t| t.state == "queued");
        let mut status = if queued {
            "已恢复等待队列，核对当前 API 后手动继续"
        } else {
            "本地工作区已就绪"
        }
        .to_string();
        if let Some(path) = std::env::args_os().skip(1).map(PathBuf::from).find(|a| {
            a.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("xitu"))
        }) {
            if !st.dirty || (!check && confirm("切换项目将替换未保存的暂存内容，确定？"))
            {
                match load_project_from_zip(&p, &path, Some(&path), "") {
                    Ok(s) => {
                        st = s;
                        persist(&p, &st)?
                    }
                    Err(e) => status = e,
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .max_blocking_threads(5)
            .enable_all()
            .build()
            .map_err(err)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(err)?;
        let cache = Cache::new(p.workspace_assets_dir.clone(), ctx.clone());
        Ok(Self {
            p,
            st,
            api: api.clone(),
            draft: api,
            selected: 0,
            templates,
            template_name: String::new(),
            stats: Value::Null,
            recent,
            gate: Gate::new(&cfg),
            edit_cfg: cfg.clone(),
            cfg,
            paused: true,
            preparing: false,
            prepared: None,
            active: 0,
            avg: (0, 0),
            rt,
            client,
            tx: Notify(tx, ctx.clone()),
            rx,
            cache,
            panel: None,
            annotator: None,
            confirm_dialog: None,
            status,
            busy: false,
            pasting: false,
            reveal_last: false,
            autosave: None,
            filter: 0,
            preview: None,
            wheel: Default::default(),
            zoom: 1.,
            pan: egui::Vec2::ZERO,
            check,
            frames: 0,
            errors: vec![],
        })
    }
    fn pending(&self) -> usize {
        self.st.tasks.iter().filter(|t| t.state == "queued").count()
    }
    fn locked(&self) -> bool {
        self.busy
            || self.active > 0
            || self.preparing
            || self.prepared.is_some()
            || self.pending() > 0
    }
    fn can_edit_api(&self) -> bool {
        !self.busy && self.active == 0 && !self.preparing && (self.paused || self.pending() == 0)
    }
    fn activate_draft(&mut self) -> Result<(), String> {
        if !self.can_edit_api() {
            return Err("请先暂停派发并等待当前请求完成".into());
        }
        save_api_profiles(&self.p, &self.draft)?;
        // A prepared request contains the old model, endpoint and credentials.
        self.prepared = None;
        self.api = self.draft.clone();
        Ok(())
    }
    fn toggle_queue(&mut self) {
        if !self.paused {
            self.paused = true;
            return;
        }
        let Some(api) = get_active_profile(&self.api).filter(|p| !p.api_key.trim().is_empty())
        else {
            self.show_api();
            self.status = "请先配置 API，保存后再继续派发".into();
            return;
        };
        if let Err(e) = endpoint(&api.endpoint) {
            self.status = e;
            return;
        }
        if confirm(&format!(
            "将继续发送 {} 个等待任务的图片和提示词到 {}\n模型：{}\n可能产生费用，确认继续？",
            self.pending(),
            api.endpoint,
            api.model
        )) {
            self.paused = false;
        }
    }
    fn dirty(&mut self) {
        self.st.dirty = true;
        self.st.updated_at = now_ms();
        self.autosave = Some(Instant::now() + Duration::from_millis(550))
    }
    fn flush(&mut self) -> bool {
        self.autosave = None;
        if let Err(e) = persist(&self.p, &self.st) {
            self.status = e;
            self.paused = true;
            self.autosave = Some(Instant::now() + Duration::from_secs(4));
            false
        } else {
            true
        }
    }
    fn reset(&mut self, st: WorkspaceState) {
        self.st = st;
        self.paused = true;
        self.panel = None;
        self.annotator = None;
        self.confirm_dialog = None;
        self.preview = None;
        self.filter = 0;
        self.recent = read_recent_projects(&self.p);
        self.autosave = Some(Instant::now());
        self.flush();
    }
    fn switch(&mut self, path: Option<PathBuf>) {
        if self.paste_in_progress() {
            return;
        }
        if self.locked() {
            self.status = "请先完成任务或取消等待队列".into();
            return;
        }
        if self.st.dirty && !confirm("工作区尚未保存为项目。继续将替换当前内容，确定？")
        {
            return;
        }
        if let Some(path) = path {
            self.busy = true;
            self.panel = None;
            self.status = "正在打开项目…".into();
            let (p, tx) = (self.p.clone(), self.tx.clone());
            self.rt.spawn_blocking(move || {
                tx.post(Event::Disk(
                    load_project_from_zip(&p, &path, Some(&path), ""),
                    false,
                ))
            });
        } else {
            self.reset(empty_workspace_state());
            if self.autosave.is_none() {
                self.status = "已新建项目".into()
            }
        }
    }
    fn open(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("ZH 洗图项目", &["xitu"])
            .pick_file()
        {
            self.switch(Some(path))
        }
    }
    fn save(&mut self, as_new: bool) {
        if self.paste_in_progress() {
            return;
        }
        if self.locked() {
            self.status = "请先完成任务或取消等待队列再保存项目".into();
            return;
        }
        let path = if as_new || self.st.project_path.is_empty() {
            let Some(mut f) = rfd::FileDialog::new()
                .set_file_name(format!("{}.xitu", self.st.project_name))
                .add_filter("ZH 洗图项目", &["xitu"])
                .save_file()
            else {
                return;
            };
            if !f
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("xitu"))
            {
                f.set_extension("xitu");
                if f.exists() && !confirm("该文件存在，是否替换？") {
                    return;
                }
            }
            f
        } else {
            PathBuf::from(&self.st.project_path)
        };
        if !self.flush() {
            return;
        }
        self.busy = true;
        self.status = "正在写入并校验项目资源…".into();
        let (p, tx, st) = (self.p.clone(), self.tx.clone(), self.st.clone());
        self.rt.spawn_blocking(move || {
            let result = serde_json::to_value(st)
                .map_err(err)
                .and_then(|v| save_project_to_file(&p, &v, &path).map(|t| t.0));
            tx.post(Event::Disk(result, true))
        });
    }
    fn pick(&mut self, mode: Import) {
        if self.paste_in_progress() {
            return;
        }
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("图片", &["png", "jpg", "jpeg", "bmp", "webp"])
            .pick_files()
        {
            self.add(files, mode)
        }
    }
    fn ref_capacity(&self, idx: Option<usize>) -> usize {
        self.st
            .tasks
            .iter()
            .enumerate()
            .filter(|(k, t)| idx.map_or(t.checked, |i| i == *k) && idle(t))
            .map(|(_, t)| (MAX_REF_IMAGES - 1).saturating_sub(t.extra_refs.len()))
            .min()
            .unwrap_or(0)
    }
    fn paste_in_progress(&mut self) -> bool {
        if self.pasting {
            self.status = "正在粘贴图片，请稍候".into();
        }
        self.pasting
    }
    fn begin_paste(&mut self, target: PasteTarget) -> Option<(PastePlan, usize)> {
        if self.paste_in_progress() {
            return None;
        }
        if self.busy {
            self.status = "文件操作中，请稍后粘贴".into();
            return None;
        }
        let request = match target {
            PasteTarget::Main => (PastePlan::Main, 500),
            PasteTarget::Refs(idx) => {
                let cap = self.ref_capacity(idx);
                if cap == 0 {
                    self.status = "请先勾选空闲任务，并确保主图与参考图合计不超过 10 张".into();
                    return None;
                }
                let ids = self
                    .st
                    .tasks
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| idx.map_or(t.checked, |k| k == *i) && idle(t))
                    .map(|(_, t)| t.id.clone())
                    .collect();
                (PastePlan::Refs(ids), cap)
            }
        };
        self.pasting = true;
        self.status = "正在读取剪贴板图片…".into();
        Some(request)
    }
    fn paste(&mut self, target: PasteTarget, seq: u32) {
        let Some((plan, capacity)) = self.begin_paste(target) else {
            return;
        };
        let (p, tx) = (self.p.clone(), self.tx.clone());
        self.rt.spawn_blocking(move || {
            let result = native::read_clipboard(seq, capacity)
                .and_then(|clip| import_clip(&p, clip, capacity));
            tx.post(Event::Pasted(plan, result));
        });
    }
    fn apply_paste(&mut self, plan: PastePlan, clip: ClipImport) -> Result<String, String> {
        let ClipImport { images, preview } = clip;
        let count = images.len();
        let first = images.first().ok_or("没有可粘贴的图片")?.asset_id.clone();
        let status = match plan {
            PastePlan::Main => {
                self.st.tasks.extend(images.into_iter().map(task));
                if matches!(self.panel, Some(Panel::Inspector(_))) {
                    self.panel = None;
                }
                self.filter = 0;
                self.reveal_last = true;
                format!("已粘贴 {count} 张主图，新建 {count} 个任务")
            }
            PastePlan::Refs(ids) => {
                let targets: Vec<_> = self
                    .st
                    .tasks
                    .iter_mut()
                    .filter(|t| ids.contains(&t.id))
                    .collect();
                if targets.len() != ids.len()
                    || targets
                        .iter()
                        .any(|t| !idle(t) || t.extra_refs.len() + count >= MAX_REF_IMAGES)
                {
                    return Err("目标任务已变化或参考图位置不足，本次未添加".into());
                }
                for t in targets {
                    t.extra_refs.extend_from_slice(&images);
                }
                format!("已为 {} 个任务各粘贴 {count} 张参考图", ids.len())
            }
        };
        if let Some(im) = preview {
            self.cache.prime(&self.tx.1, &first, im);
        }
        self.dirty();
        Ok(status)
    }
    fn drop_files(&mut self, files: Vec<PathBuf>) {
        self.add(files, Import::Each);
    }
    fn add(&mut self, files: Vec<PathBuf>, mode: Import) {
        if self.paste_in_progress() {
            return;
        }
        if self.busy || files.is_empty() {
            return;
        }
        if files.len() == 1
            && files[0]
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("xitu"))
        {
            self.switch(Some(files[0].clone()));
            return;
        }
        if let Import::Refs(i) = mode {
            if files.len() > self.ref_capacity(i) {
                self.status = "请选中空闲任务，主图与参考图合计最多 10 张".into();
                return;
            }
        }
        self.busy = true;
        self.status = format!("正在导入 {} 个文件…", files.len());
        let (p, tx) = (self.p.clone(), self.tx.clone());
        self.rt.spawn_blocking(move || {
            if !matches!(mode, Import::Each) {
                tx.post(match import_file_set(&p, files) {
                    Ok(list) => Event::Imported(mode, list, vec![]),
                    Err(e) => Event::Imported(mode, vec![], vec![e]),
                });
                return;
            }
            let (mut refs, mut errors) = (vec![], vec![]);
            for f in files {
                match import(&p, &f) {
                    Ok(r) => refs.push(r),
                    Err(e) => errors.push(format!("{}：{e}", f.display())),
                }
            }
            tx.post(Event::Imported(mode, refs, errors))
        });
    }
    fn export(&mut self, all: bool, idx: Option<usize>) {
        if self.busy {
            return;
        }
        let mut dialog = rfd::FileDialog::new();
        if let Some(i) = idx {
            let Some(h) = self.st.tasks.get(i).and_then(active) else {
                self.status = "当前任务没有可下载的成图".into();
                return;
            };
            dialog = dialog.set_title(format!("选择保存 V{} 成图的文件夹", h.version));
        }
        let Some(dir) = dialog.pick_folder() else {
            return;
        };
        self.busy = true;
        self.status = "正在导出图片…".into();
        let (p, tx) = (self.p.clone(), self.tx.clone());
        let st = match idx {
            Some(i) => WorkspaceState {
                tasks: vec![self.st.tasks[i].clone()],
                ..empty_workspace_state()
            },
            None => self.st.clone(),
        };
        self.rt
            .spawn_blocking(move || tx.post(Event::Export(export(&p, &st, &dir, all))));
    }
    fn enqueue(&mut self, idx: Option<usize>) {
        if self.paste_in_progress() {
            return;
        }
        if self.busy || (self.preparing && self.pending() == 0) {
            self.status = "请稍候，正在释放上一批资源".into();
            return;
        }
        let Some(api) = get_active_profile(&self.api).filter(|p| !p.api_key.trim().is_empty())
        else {
            self.show_api();
            self.status = "请先配置生图 API".into();
            return;
        };
        if let Err(e) = endpoint(&api.endpoint) {
            self.status = e;
            return;
        }
        let ids: Vec<_> = self
            .st
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                idx.map_or(t.checked, |k| k == *i) && idle(t) && !t.prompt.trim().is_empty()
            })
            .map(|(i, _)| i)
            .collect();
        if ids.is_empty() {
            self.status = "请勾选空闲任务，并将提示词应用到任务".into();
            return;
        }
        let single = idx.map(|i| &self.st.tasks[i]);
        let tasks = ids
            .into_iter()
            .map(|i| self.st.tasks[i].id.clone())
            .collect();
        self.confirm_dialog = Some(ui::ConfirmRequest::queue(tasks, single, api));
    }
    fn commit_queue(&mut self, tasks: std::collections::HashSet<String>) {
        let ids: Vec<_> = self
            .st
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| tasks.contains(&t.id) && idle(t) && !t.prompt.trim().is_empty())
            .map(|(i, _)| i)
            .collect();
        if ids.len() != tasks.len() || self.busy || self.pasting {
            self.status = "任务已变化，请重新确认".into();
            return;
        }
        let new = self.pending() == 0 && self.active == 0;
        for i in ids {
            let t = &mut self.st.tasks[i];
            t.state = "queued".into();
            t.msg.clear();
            t.checked = true
        }
        if new {
            self.paused = false;
            self.avg = (0, 0)
        }
        self.dirty();
        self.status = "已加入队列".into();
        self.flush();
    }
    fn cancel(&mut self) {
        self.paused = true;
        self.prepared = None;
        for t in &mut self.st.tasks {
            if t.state == "queued" {
                t.state = if t.history.is_empty() { "idle" } else { "done" }.into()
            }
        }
        self.dirty();
        self.status = "已取消等待任务，已发出的请求将继续接收结果".into()
    }
    fn step(&mut self) {
        if self.paused || self.busy || self.preparing {
            return;
        }
        let now = Instant::now();
        // Overlap one local encode with rate limiting; never bypass the send gate.
        if now < self.gate.until || self.pending() == 0 {
            return;
        }
        if self.prepared.is_some() && !self.gate.ready(now, &self.cfg, self.active) {
            return;
        }
        if !memory_ready() {
            self.status = "可用内存不足，暂停派发，等待释放…".into();
            return;
        }
        let (p, tx) = (self.p.clone(), self.tx.clone());
        if let Some((j, body)) = self.prepared.take() {
            let Some(t) = self
                .st
                .tasks
                .iter_mut()
                .find(|t| t.id == j.id && t.state == "queued")
            else {
                return;
            };
            t.state = "running".into();
            self.dirty();
            if !self.flush() {
                if let Some(t) = self.st.tasks.iter_mut().find(|t| t.id == j.id) {
                    t.state = "queued".into()
                }
                return;
            }
            self.gate.sent.push_back(Instant::now());
            self.active += 1;
            let c = self.client.clone();
            self.rt.spawn(async move {
                let id = j.id.clone();
                let res = send(c, p, *j, body).await;
                tx.post(Event::Complete(id, res))
            });
            return;
        }
        let Some(t) = self.st.tasks.iter().find(|t| t.state == "queued") else {
            return;
        };
        let Some(api) = get_active_profile(&self.api)
            .filter(|a| !a.api_key.is_empty())
            .cloned()
        else {
            self.paused = true;
            self.status = "请先配置 API".into();
            return;
        };
        let j = Box::new(Job::new(t, &self.st.size, api));
        self.preparing = true;
        self.rt.spawn_blocking(move || {
            let res = payload_refs(&p, &j.refs, &j.prompt, &j.size, &j.api);
            tx.post(Event::Prepared(j, res))
        });
    }
    fn receive(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Note(msg) => self.status = msg,
                Event::Disk(res, saved) => {
                    self.busy = false;
                    match res {
                        Ok(st) => {
                            self.status = format!(
                                "{} · {} 个任务，{} 版成图",
                                if saved {
                                    "项目已保存"
                                } else {
                                    "已打开"
                                },
                                st.tasks.len(),
                                st.tasks.iter().map(|t| t.history.len()).sum::<usize>()
                            );
                            self.reset(st)
                        }
                        Err(e) => self.status = e,
                    }
                }
                Event::Export(r) => {
                    self.busy = false;
                    self.status = r
                        .map(|n| format!("已导出 {n} 张图片，不覆盖同名文件"))
                        .unwrap_or_else(|e| e)
                }
                Event::Pasted(plan, result) => {
                    self.pasting = false;
                    self.errors.clear();
                    self.status = result
                        .and_then(|clip| self.apply_paste(plan, clip))
                        .unwrap_or_else(|e| e);
                }
                Event::Imported(mode, list, errors) => {
                    self.busy = false;
                    self.errors = errors;
                    let count = list.len();
                    if !list.is_empty() && (self.errors.is_empty() || matches!(mode, Import::Each))
                    {
                        match mode {
                            Import::Each => self.st.tasks.extend(list.into_iter().map(task)),
                            Import::Refs(idx) => {
                                for (i, t) in self.st.tasks.iter_mut().enumerate() {
                                    if idx.map_or(t.checked, |k| k == i) && idle(t) {
                                        t.extra_refs.extend(list.clone());
                                        t.checked = true
                                    }
                                }
                            }
                        }
                        self.dirty();
                        if let Import::Refs(idx) = mode {
                            let n = self
                                .st
                                .tasks
                                .iter()
                                .enumerate()
                                .filter(|(k, t)| idx.map_or(t.checked, |i| i == *k) && idle(t))
                                .count();
                            self.status = format!("已为 {n} 个任务各添加 {count} 张参考图");
                        } else {
                            self.filter = 0;
                            self.reveal_last = true;
                            self.status = format!("已导入 {count} 张主图，新建 {count} 个任务");
                        }
                    }
                    if !self.errors.is_empty() {
                        self.status = if count > 0 && matches!(mode, Import::Each) {
                            format!(
                                "已新建 {count} 个主图任务，{} 个文件无法导入：{}",
                                self.errors.len(),
                                self.errors[0]
                            )
                        } else if self.errors.len() == 1 {
                            self.errors[0].clone()
                        } else {
                            format!("{} 个文件无法导入：{}", self.errors.len(), self.errors[0])
                        };
                    }
                }
                Event::Prepared(j, r) => {
                    self.preparing = false;
                    if let Some(t) = self
                        .st
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == j.id && t.state == "queued")
                    {
                        match r {
                            Ok(b) => self.prepared = Some((j, b)),
                            Err(e) => {
                                t.state = "error".into();
                                t.msg = e.clone();
                                self.status = e;
                                t.checked = false;
                                self.dirty()
                            }
                        }
                    }
                }
                Event::Complete(id, o) => {
                    self.active = self.active.saturating_sub(1);
                    self.gate.finish(&self.cfg, o.status, o.retry);
                    if let Some(t) = self.st.tasks.iter_mut().find(|t| t.id == id) {
                        match o.result {
                            Ok(h) => {
                                self.avg.0 += o.elapsed;
                                self.avg.1 += 1;
                                t.last_generated_prompt = h.prompt.clone();
                                t.next_version = h.version.saturating_add(1);
                                t.history.push(h);
                                t.active_index = t.history.len() as i32 - 1;
                                t.state = "done".into();
                                t.checked = false;
                                t.msg.clear();
                                self.status = format!(
                                    "已完成 {} · {:.1} 秒",
                                    t.file_name,
                                    o.elapsed as f32 / 1000.
                                );
                            }
                            Err(msg) => {
                                t.state = "error".into();
                                t.msg = msg.clone();
                                t.checked = false;
                                self.status = msg;
                                if matches!(o.status, 0 | 401 | 402 | 403 | 404 | 500..=599) {
                                    self.paused = true;
                                    self.status.push_str(" · 已暂停，未自动重试")
                                }
                            }
                        }
                        self.dirty();
                        self.flush();
                    }
                    if self.panel == Some(Panel::Usage) {
                        self.stats = usage::build_usage_summary(&self.p, &self.api, None)
                    }
                }
            }
        }
    }
}
fn idle(t: &TaskItem) -> bool {
    !matches!(t.state.as_str(), "running" | "queued")
}
fn memory_ready() -> bool {
    use windows_sys::Win32::System::SystemInformation::*;
    unsafe {
        let mut s: MEMORYSTATUSEX = std::mem::zeroed();
        s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        GlobalMemoryStatusEx(&mut s) == 0 || s.ullAvailPhys > 640 * 1024 * 1024
    }
}
