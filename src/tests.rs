use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};
struct Sandbox(AppPaths);
impl Sandbox {
    fn new() -> Self {
        let p = AppPaths::at(std::env::temp_dir().join(format!("zh-native-test-{}", uid())));
        fs::create_dir(&p.data_dir).unwrap();
        fs::create_dir_all(&p.workspace_assets_dir).unwrap();
        Self(p)
    }
    fn source(&self) -> ExtraRef {
        let f = self.0.data_dir.join("客厅 测试.png");
        fs::write(&f, include_bytes!("../icon.png")).unwrap();
        import(&self.0, &f).unwrap()
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let Ok(path) = self.0.data_dir.canonicalize() else {
            return;
        };
        let base = std::env::temp_dir().canonicalize().unwrap();
        if path.parent() == Some(base.as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("zh-native-test-")
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}
fn example() -> ApiProfilesStore {
    sanitize_profiles(
        &json!([{"name":"demo","model":"model-local","apiKey":"local-dummy-no-cloud","volcAk":"fake-foo","volcSk":"fake-bar","unitPrice":0.25}]),
        None,
    )
}
#[test]
fn encrypted_configuration_roundtrip() {
    let d = Sandbox::new();
    let a = example();
    save_api_profiles(&d.0, &a).unwrap();
    assert!(
        !String::from_utf8_lossy(&fs::read(&d.0.profiles_path).unwrap())
            .contains("local-dummy-no-cloud")
    );
    assert!(!d.0.data_dir.join("ark-config.json").exists());
    assert_eq!(
        try_load(&d.0).unwrap().profiles[0].api_key,
        "local-dummy-no-cloud"
    );
}
#[test]
fn single_download_preserves_selected_version_bytes_and_existing_files() {
    let d = Sandbox::new();
    let mut t = task(d.source());
    for version in 1..=2 {
        let asset_id = format!("result{version}.png");
        fs::write(
            d.0.workspace_assets_dir.join(&asset_id),
            [version as u8; 10],
        )
        .unwrap();
        t.history.push(HistoryItem {
            id: uid(),
            version,
            asset_id,
            prompt: String::new(),
            size: "2K".into(),
            ref_count: 1,
            created_at: now_ms(),
        });
    }
    t.active_index = 0;
    t.checked = false;
    let mut st = empty_workspace_state();
    st.tasks.push(t);
    let dir = d.0.data_dir.join("downloads");
    fs::create_dir(&dir).unwrap();
    let original = dir.join("客厅 测试_洗图_v1.png");
    fs::write(&original, b"existing").unwrap();
    assert_eq!(export(&d.0, &st, &dir, false).unwrap(), 1);
    assert_eq!(fs::read(original).unwrap(), b"existing");
    assert_eq!(
        fs::read(dir.join("客厅 测试_洗图_v1_1.png")).unwrap(),
        [1; 10]
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn project_2000_tasks_201_versions_roundtrip() {
    let d = Sandbox::new();
    let src = d.source();
    let mut st = empty_workspace_state();
    st.tasks = (0..2000).map(|_| task(src.clone())).collect();
    let t = &mut st.tasks[0];
    t.extra_refs.push(src.clone());
    t.prompt = "原构图".repeat(6000);
    for k in 1..=201 {
        t.history.push(HistoryItem {
            id: uid(),
            version: k,
            asset_id: src.asset_id.clone(),
            prompt: "测试多版本".into(),
            size: "2K".into(),
            ref_count: 2,
            created_at: now_ms(),
        })
    }
    t.active_index = 200;
    t.next_version = 202;
    let f = d.0.data_dir.join("中文 项目.xitu");
    save_project_to_file(&d.0, &json!(st), &f).unwrap();
    let restored = load_project_from_zip(&d.0, &f, Some(&f), "").unwrap();
    assert_eq!(restored.tasks.len(), 2000);
    assert_eq!(restored.tasks[0].prompt, st.tasks[0].prompt);
    assert_eq!(restored.tasks[0].history.len(), 201);
    assert_eq!(active(&restored.tasks[0]).unwrap().version, 201);
    assert_eq!(
        restored.tasks[0].extra_refs[0].asset_id,
        restored.tasks[1].src_asset_id
    );
    assert_ne!(restored.tasks[0].src_asset_id, src.asset_id);
    assert_eq!(export(&d.0, &restored, &d.0.data_dir, false).unwrap(), 1);
    assert_eq!(export(&d.0, &restored, &d.0.data_dir, false).unwrap(), 1);
    assert!(d.0.data_dir.join("客厅 测试_洗图_v201_1.png").is_file());
}
#[test]
fn save_missing_resource_preserves_previous_file() {
    let d = Sandbox::new();
    let mut st = empty_workspace_state();
    let mut t = task(d.source());
    t.src_asset_id = "missing123.png".into();
    st.tasks.push(t);
    let f = d.0.data_dir.join("safe.xitu");
    fs::write(&f, "before").unwrap();
    assert!(save_project_to_file(&d.0, &json!(st), &f).is_err());
    assert_eq!(fs::read(f).unwrap(), b"before");
    st.tasks[0].src_asset_id = "../invalid.png".into();
    assert!(checked(&json!(st)).is_err());
}
#[test]
fn restore_no_duplicate_requests() {
    let d = Sandbox::new();
    let mut st = empty_workspace_state();
    for k in ["queued", "running"] {
        let mut t = task(d.source());
        t.state = k.into();
        st.tasks.push(t)
    }
    persist(&d.0, &st).unwrap();
    let x = restore(&d.0).unwrap();
    assert_eq!(x.tasks[0].state, "queued");
    assert_eq!(x.tasks[1].state, "error");
    assert!(!x.tasks[1].checked);
}
#[test]
fn ordered_json_images_and_escaping() {
    let d = Sandbox::new();
    let a = example();
    let src = d.source();
    let other = d.0.data_dir.join("other.jpg");
    image::load_from_memory(include_bytes!("../icon.png"))
        .unwrap()
        .into_rgb8()
        .save(&other)
        .unwrap();
    let r = import(&d.0, &other).unwrap();
    let text = "引号\"\\多行\n!";
    for n in [1, 2, 10, 11] {
        let mut ids = vec![r.asset_id.clone(); n];
        ids[0] = src.asset_id.clone();
        let result = payload(&d.0, &ids, text, "1.5K", &a.profiles[0]);
        if n > 10 {
            assert!(result.is_err());
            continue;
        }
        let msg: Value = serde_json::from_slice(&result.unwrap()).unwrap();
        assert_eq!(msg["prompt"], text);
        assert_eq!(msg["size"], "1.5K");
        if n == 1 {
            assert!(msg["image"].is_string())
        } else {
            assert_eq!(msg["image"].as_array().unwrap().len(), n);
            assert!(msg["image"][0]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;"));
            assert!(msg["image"][1]
                .as_str()
                .unwrap()
                .starts_with("data:image/jpeg;"))
        }
    }
}
#[test]
fn throttle_and_cooldown() {
    let mut cfg = Limits::default();
    let mut gate = Gate::new(&cfg);
    let start = Instant::now();
    assert!(!gate.ready(start, &cfg, 5));
    gate.sent.push_back(start);
    assert!(!gate.ready(start + Duration::from_millis(1333), &cfg, 0));
    assert!(gate.ready(start + Duration::from_millis(1334), &cfg, 0));
    cfg.ipm = 1;
    assert!(!gate.ready(start + Duration::from_secs(59), &cfg, 0));
    assert!(gate.ready(start + Duration::from_secs(60), &cfg, 0));
    gate.finish(&cfg, 429, 15);
    assert_eq!(gate.limit, 2);
    assert!(!gate.ready(Instant::now(), &cfg, 0));
    gate.until = Instant::now();
    for _ in 0..4 {
        gate.finish(&cfg, 200, 0)
    }
    assert_eq!(gate.limit, 3);
}
fn mock(mut s: TcpStream, code: u16, lag: u64) {
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(&s);
    let mut len = 0;
    let mut request = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(raw) = line.to_lowercase().strip_prefix("content-length: ") {
            len = raw.trim().parse::<usize>().unwrap()
        }
        request.push_str(&line)
    }
    assert!(request.starts_with("POST /images/generations "));
    assert!(request
        .to_lowercase()
        .contains("authorization: bearer local-dummy-no-cloud"));
    let mut data = vec![0; len];
    reader.read_exact(&mut data).unwrap();
    let v: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(v["model"], "model-local");
    assert!(v["image"].is_string());
    assert_eq!(v["prompt"], "改善灯光");
    let body=if code==200{json!({"data":[{"b64_json":STANDARD.encode(include_bytes!("../icon.png"))}],"usage":{"total_tokens":23,"output_tokens":19}})}else{json!({"error":{"message":"limit"}})}.to_string();
    thread::sleep(Duration::from_millis(lag));
    write!(s,"HTTP/1.1 {code} answer\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 7\r\nContent-Type: application/json\r\n\r\n{}",body.len(),body).unwrap();
}
fn exercise(count: usize, code: u16) -> usize {
    let d = Sandbox::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/images/generations",
        listener.local_addr().unwrap()
    );
    let peak = Arc::new(AtomicUsize::new(0));
    let now = Arc::new(AtomicUsize::new(0));
    let high = peak.clone();
    let server = thread::spawn(move || {
        let mut threads = vec![];
        for _ in 0..count {
            let (s, _) = listener.accept().unwrap();
            let (high, now) = (high.clone(), now.clone());
            threads.push(thread::spawn(move || {
                let active = now.fetch_add(1, Ordering::SeqCst) + 1;
                high.fetch_max(active, Ordering::SeqCst);
                mock(s, code, 700);
                now.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for t in threads {
            t.join().unwrap()
        }
    });
    let mut app = App::new(d.0.clone(), &Context::default(), false).unwrap();
    app.api = example();
    app.api.profiles[0].endpoint = url;
    app.client = reqwest::Client::builder().no_proxy().build().unwrap();
    app.cfg.ipm = 600;
    app.cfg.max = 5;
    app.paused = false;
    for _ in 0..count {
        let mut t = task(d.source());
        t.state = "queued".into();
        t.prompt = "改善灯光".into();
        app.st.tasks.push(t)
    }
    let start = Instant::now();
    while app.pending() > 0 || app.active > 0 {
        app.receive();
        app.step();
        thread::sleep(Duration::from_millis(3));
        assert!(start.elapsed().as_secs() < 12, "{}", app.status)
    }
    server.join().unwrap();
    let summary = usage::build_usage_summary(&d.0, &app.api, None);
    assert_eq!(summary["overall"]["total"]["requests"], count);
    if code == 200 {
        assert_eq!(summary["overall"]["total"]["tokens"], count * 23);
        for t in restore(&d.0).unwrap().tasks {
            assert_eq!(t.history.len(), 1);
            assert_eq!(
                fs::read(d.0.workspace_assets_dir.join(&t.history[0].asset_id)).unwrap(),
                include_bytes!("../icon.png")
            );
        }
    } else {
        assert_eq!(app.gate.limit, 2);
        assert!(app.gate.until > Instant::now());
        assert_eq!(app.st.tasks[0].state, "error");
        assert_eq!(app.pending(), 0)
    }
    peak.load(Ordering::SeqCst)
}
#[test]
fn five_parallel_loopback_jobs() {
    assert_eq!(exercise(6, 200), 5)
}
#[test]
fn http_429_no_replay() {
    assert_eq!(exercise(1, 429), 1)
}
#[test]
fn paused_queue_can_configure_api_and_discards_old_payload() {
    let d = Sandbox::new();
    let mut st = empty_workspace_state();
    let mut t = task(d.source());
    t.state = "queued".into();
    t.prompt = "改善灯光".into();
    st.tasks.push(t);
    persist(&d.0, &st).unwrap();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    app.toggle_queue();
    assert!(app.paused && app.panel == Some(Panel::Api) && app.can_edit_api());
    app.draft = example();
    app.draft.profiles[0].endpoint = "http://127.0.0.1:1/images/generations".into();
    app.activate_draft().unwrap();
    app.paused = false;
    app.cfg.ipm = 1;
    app.gate.sent.push_back(Instant::now());
    app.step();
    assert!(app.preparing && !app.can_edit_api());
    let start = Instant::now();
    while app.preparing {
        app.receive();
        thread::sleep(Duration::from_millis(2));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    app.step();
    assert!(app.prepared.is_some() && app.active == 0);
    assert!(app.activate_draft().is_err());
    app.toggle_queue();
    app.draft.profiles[0].model = "model-new".into();
    app.activate_draft().unwrap();
    assert!(app.prepared.is_none() && app.paused);
    assert_eq!(app.pending(), 1);
    assert_eq!(get_active_profile(&app.api).unwrap().model, "model-new");
}
#[test]
fn unused_cache_excludes_live_and_unrelated_files() {
    let d = Sandbox::new();
    let mut st = empty_workspace_state();
    let mut t = task(d.source());
    t.extra_refs.push(d.source());
    st.tasks.push(t);
    let orphan = d.source();
    fs::write(d.0.workspace_assets_dir.join("sample123.png"), b"unrelated").unwrap();
    assert_eq!(
        unused_files(&d.0, &st).unwrap(),
        vec![d.0.workspace_assets_dir.join(orphan.asset_id)]
    );
}

#[test]
fn clipboard_png_and_dib_roundtrip() {
    use native::Clip;
    use std::io::Cursor;
    let d = Sandbox::new();
    let png = include_bytes!("../icon.png");
    let img = image::load_from_memory(png).unwrap();
    let mut bmp = Cursor::new(Vec::new());
    img.to_rgb8()
        .write_to(&mut bmp, image::ImageFormat::Bmp)
        .unwrap();
    // CF_DIB has no 14-byte BITMAPFILEHEADER.
    let dib = bmp.into_inner()[14..].to_vec();
    for (clip, alpha) in [(Clip::Png(png.to_vec()), true), (Clip::Dib(dib), false)] {
        let pasted = import_clip(&d.0, clip, 1).unwrap();
        assert!(pasted.preview.is_some());
        let refs = pasted.images;
        let decoded = image::open(d.0.workspace_assets_dir.join(&refs[0].asset_id)).unwrap();
        assert_eq!(decoded.to_rgb8(), img.to_rgb8());
        if alpha {
            assert_eq!(decoded.to_rgba8(), img.to_rgba8());
        }
    }
    assert!(import_clip(&d.0, Clip::Dib(vec![0; 40]), 1).is_err());
    assert!(import_clip(&d.0, Clip::Png(vec![0; 8]), 1).is_err());
}
#[test]
fn clipboard_files_preserve_order_and_reject_overflow() {
    use native::Clip;
    let d = Sandbox::new();
    let files: Vec<_> = ["一号 图.png", "第二张.png"]
        .iter()
        .map(|name| {
            let file = d.0.data_dir.join(name);
            fs::write(&file, include_bytes!("../icon.png")).unwrap();
            file
        })
        .collect();
    assert!(import_clip(&d.0, Clip::Files(files.clone()), 1).is_err());
    assert!(import_clip(
        &d.0,
        Clip::Files(vec![files[0].clone(), d.0.data_dir.join("missing.jpg")]),
        2
    )
    .is_err());
    assert_eq!(fs::read_dir(&d.0.workspace_assets_dir).unwrap().count(), 0);
    let refs = import_clip(&d.0, Clip::Files(files), 2).unwrap().images;
    assert_eq!(refs[0].file_name, "一号 图.png");
    assert_eq!(refs[1].file_name, "第二张.png");
}
#[test]
fn paste_destinations_respect_selection_and_running_tasks() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    app.st.tasks = (0..4).map(|_| task(d.source())).collect();
    app.st.tasks[2].checked = false;
    app.st.tasks[3].state = "running".into();
    let r = d.source();
    app.tx
        .post(Event::Imported(Import::Refs(None), vec![r.clone()], vec![]));
    app.receive();
    assert_eq!(app.ref_capacity(None), 8);
    assert_eq!(app.ref_capacity(Some(2)), 9);
    assert_eq!(app.ref_capacity(Some(3)), 0);
    app.tx.post(Event::Imported(
        Import::Refs(Some(2)),
        vec![r.clone()],
        vec![],
    ));
    app.receive();
    assert_eq!(
        app.st
            .tasks
            .iter()
            .map(|t| t.extra_refs.len())
            .collect::<Vec<_>>(),
        vec![1, 1, 1, 0]
    );
    app.st.tasks[0].extra_refs = vec![r; 9];
    assert_eq!(app.ref_capacity(None), 0);
    assert_eq!(app.ref_capacity(Some(1)), 8);
    assert!(app.flush());
    assert_eq!(restore(&d.0).unwrap().tasks[2].extra_refs.len(), 1);
}
#[test]
fn dark_default_and_toolbar_choice_persist() {
    let d = Sandbox::new();
    let ctx = Context::default();
    let mut app = App::new(d.0.clone(), &ctx, true).unwrap();
    assert!(app.cfg.dark && ctx.style().visuals.dark_mode);
    app.toggle_theme(&ctx);
    assert!(!app.cfg.dark && !ctx.style().visuals.dark_mode);
    drop(app);
    let mut reopened = App::new(d.0.clone(), &ctx, true).unwrap();
    assert!(!reopened.cfg.dark && !ctx.style().visuals.dark_mode);
    reopened.toggle_theme(&ctx);
    assert!(ctx.style().visuals.dark_mode);
}

#[test]
fn clipboard_main_and_reference_pastes_do_not_disable_window() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    app.st.tasks.push(task(d.source()));
    let (plan, cap) = app.begin_paste(PasteTarget::Main).unwrap();
    assert!(app.pasting && !app.busy && !app.locked());
    let clip = || native::Clip::Png(include_bytes!("../icon.png").to_vec());
    app.tx
        .post(Event::Pasted(plan, import_clip(&d.0, clip(), cap)));
    app.receive();
    assert!(app.reveal_last && !app.pasting && !app.busy);
    assert_eq!(app.st.tasks.len(), 2);
    assert!(app.st.tasks[0].extra_refs.is_empty());
    app.st.tasks[1].checked = false;
    let (plan, cap) = app.begin_paste(PasteTarget::Refs(None)).unwrap();
    assert!(!app.busy && app.pasting);
    app.st.tasks[0].checked = false;
    app.st.tasks[1].checked = true;
    app.st.tasks.swap(0, 1);
    app.tx
        .post(Event::Pasted(plan, import_clip(&d.0, clip(), cap)));
    app.receive();
    assert_eq!(app.st.tasks[1].extra_refs.len(), 1);
    assert!(app.st.tasks[0].extra_refs.is_empty());
    let (plan, cap) = app.begin_paste(PasteTarget::Refs(Some(1))).unwrap();
    app.tx
        .post(Event::Pasted(plan, import_clip(&d.0, clip(), cap)));
    app.receive();
    assert!(app.flush());
    assert_eq!(restore(&d.0).unwrap().tasks[1].extra_refs.len(), 2);
}
#[test]
fn clipboard_destination_changes_are_atomic() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    assert!(app.begin_paste(PasteTarget::Refs(None)).is_none());
    app.st.tasks = vec![task(d.source()), task(d.source())];
    let (plan, _) = app.begin_paste(PasteTarget::Refs(None)).unwrap();
    assert!(app.begin_paste(PasteTarget::Main).is_none());
    app.switch(None);
    assert_eq!(app.st.tasks.len(), 2);
    app.st.tasks[1].state = "running".into();
    app.tx.post(Event::Pasted(
        plan,
        Ok(ClipImport {
            images: vec![d.source()],
            preview: None,
        }),
    ));
    app.receive();
    assert!(!app.pasting && app.st.tasks.iter().all(|t| t.extra_refs.is_empty()));
    let (plan, _) = app.begin_paste(PasteTarget::Main).unwrap();
    app.tx.post(Event::Pasted(plan, Err("读取失败".into())));
    app.receive();
    assert!(!app.pasting && !app.busy);
    assert_eq!(app.status, "读取失败");
}

fn wait_for_import(app: &mut App) {
    let until = Instant::now() + Duration::from_secs(5);
    while app.busy && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
        app.receive();
    }
    assert!(!app.busy);
}
#[test]
fn explorer_drop_and_picker_create_independent_main_tasks_in_order() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    let names = ["客厅.png", "书房.png", "卧室.png"];
    let files: Vec<_> = names
        .iter()
        .map(|name| {
            let file = d.0.data_dir.join(name);
            fs::write(&file, include_bytes!("../icon.png")).unwrap();
            file
        })
        .collect();
    app.drop_files(files.clone());
    wait_for_import(&mut app);
    assert_eq!(
        app.st
            .tasks
            .iter()
            .map(|t| t.file_name.as_str())
            .collect::<Vec<_>>(),
        names
    );
    assert!(app.reveal_last);
    app.drop_files(vec![files[0].clone()]);
    wait_for_import(&mut app);
    assert_eq!(app.st.tasks.len(), 4);
    app.add(files, Import::Each);
    wait_for_import(&mut app);
    assert_eq!(app.st.tasks.len(), 7);
    assert!(app.st.tasks.iter().all(|t| t.extra_refs.is_empty()));
    assert_eq!(
        app.st
            .tasks
            .iter()
            .map(|t| &t.id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        7
    );
}
#[test]
fn large_drop_skips_only_bad_files_and_reference_sets_stay_atomic() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    let path = d.0.data_dir.join("one.png");
    fs::write(&path, include_bytes!("../icon.png")).unwrap();
    let bad = d.0.data_dir.join("missing.png");
    let mut files = vec![path.clone(); MAX_REF_IMAGES + 1];
    files.insert(2, bad.clone());
    app.drop_files(files);
    wait_for_import(&mut app);
    assert_eq!(app.st.tasks.len(), MAX_REF_IMAGES + 1);
    assert_eq!(app.errors.len(), 1);
    app.add(vec![path.clone(); MAX_REF_IMAGES], Import::Refs(Some(0)));
    assert!(!app.busy);
    app.add(vec![path, bad], Import::Refs(Some(0)));
    wait_for_import(&mut app);
    assert!(app.st.tasks.iter().all(|t| t.extra_refs.is_empty()));
    assert_eq!(
        fs::read_dir(&d.0.workspace_assets_dir).unwrap().count(),
        MAX_REF_IMAGES + 1
    );
}
#[test]
fn delete_snapshot_never_expands_when_other_jobs_finish() {
    let d = Sandbox::new();
    let mut app = App::new(d.0.clone(), &Context::default(), true).unwrap();
    app.st.tasks = (0..3).map(|_| task(d.source())).collect();
    app.st.tasks[2].state = "running".into();
    let request = ui::ConfirmRequest::selected(&app.st.tasks, 0);
    let removed = app.st.tasks[0].id.clone();
    app.st.tasks[1].state = "queued".into();
    app.st.tasks[2].state = "done".into();
    app.st.tasks.reverse();
    app.apply_confirmation(request);
    assert_eq!(app.st.tasks.len(), 2);
    assert!(app.st.tasks.iter().all(|t| t.id != removed));
    assert!(app.st.dirty);
}

// Drive the actual application frame using synthetic files and the painted button positions.
#[test]
fn drop_then_modal_delete_requires_an_explicit_choice() {
    use egui::{Event as E, Modifiers, Pos2, RawInput};
    let d = Sandbox::new();
    let ctx = Context::default();
    let mut app = App::new(d.0.clone(), &ctx, true).unwrap();
    app.check = false;
    let mut frame = eframe::Frame::_new_kittest();
    let input = |events, dropped_files| RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(1280., 820.),
        )),
        events,
        dropped_files,
        ..Default::default()
    };
    let files: Vec<_> = ["a.png", "b.png", "c.png"]
        .into_iter()
        .map(|name| {
            let file = d.0.data_dir.join(name);
            fs::write(&file, include_bytes!("../icon.png")).unwrap();
            egui::DroppedFile {
                path: Some(file),
                ..Default::default()
            }
        })
        .collect();
    let mut run =
        |app: &mut App, raw| ctx.run(raw, |ctx| eframe::App::update(app, ctx, &mut frame));
    let idle = || input(vec![], vec![]);
    let click = |pos| {
        input(
            vec![
                E::PointerMoved(pos),
                E::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                E::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            vec![],
        )
    };
    let escape = || {
        input(
            vec![E::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            vec![],
        )
    };
    let button = |out: &egui::FullOutput, label: &str| {
        out.shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("button not found: {label}"))
    };
    run(&mut app, input(vec![], files.clone()));
    wait_for_import(&mut app);
    assert_eq!(app.st.tasks.len(), 3);
    assert!(app.st.tasks.iter().all(|t| t.extra_refs.is_empty()));
    run(&mut app, idle());
    let out = run(&mut app, idle());
    let invert = button(&out, "反选");
    let delete = button(&out, "删除已选");
    run(&mut app, click(delete));
    assert!(app.confirm_dialog.is_some());
    run(&mut app, idle());
    run(&mut app, click(invert));
    run(&mut app, escape());
    let out = run(&mut app, input(vec![], files));
    assert!(app.confirm_dialog.is_some() && !app.busy);
    assert!(app.st.tasks.iter().all(|t| t.checked));
    run(&mut app, click(button(&out, "取消")));
    assert!(app.confirm_dialog.is_none());
    assert_eq!(app.st.tasks.len(), 3);
    run(&mut app, idle());
    let out = run(&mut app, idle());
    run(&mut app, click(button(&out, "×")));
    assert!(app.confirm_dialog.is_some());
    run(&mut app, idle());
    let out = run(&mut app, idle());
    run(&mut app, click(button(&out, "确定")));
    assert!(app.confirm_dialog.is_none());
    assert_eq!(app.st.tasks.len(), 2);
    run(&mut app, idle());
    run(&mut app, idle());
    run(&mut app, click(delete));
    run(&mut app, idle());
    let out = run(&mut app, idle());
    run(&mut app, click(button(&out, "确定")));
    assert!(app.confirm_dialog.is_none() && app.st.tasks.is_empty());
    assert!(d.0.data_dir.join("a.png").exists());

    let src = d.source();
    let mut t = task(src.clone());
    t.history.push(HistoryItem {
        id: uid(),
        version: 1,
        asset_id: src.asset_id,
        prompt: "demo".into(),
        size: "2K".into(),
        ref_count: 1,
        created_at: now_ms(),
    });
    t.active_index = 0;
    t.compare_mode = true;
    t.state = "done".into();
    app.st.tasks.push(t);
    app.api = example();
    app.api.profiles[0].endpoint = "http://127.0.0.1:1/images/generations".into();
    app.st.tasks[0].prompt = "改善灯光".into();
    app.st.tasks[0].checked = true;
    run(&mut app, idle());
    let out = run(&mut app, idle());
    run(&mut app, click(button(&out, "重绘")));
    run(&mut app, idle());
    let out = run(&mut app, escape());
    assert!(app.confirm_dialog.is_some() && app.pending() == 0);
    button(&out, "确认重绘");
    run(&mut app, click(button(&out, "取消")));
    assert!(app.confirm_dialog.is_none() && app.pending() == 0);
    run(&mut app, idle());
    app.enqueue(None);
    run(&mut app, idle());
    let out = run(&mut app, idle());
    assert_eq!(app.pending(), 0);
    run(&mut app, click(button(&out, "加入队列")));
    assert!(app.confirm_dialog.is_none() && app.pending() == 1);
    app.cancel();
    app.panel = Some(Panel::Inspector(0));
    run(&mut app, idle());
    run(&mut app, idle());
    let out = run(&mut app, idle());
    let close = button(&out, "关闭");
    run(&mut app, click(button(&out, "删除")));
    assert!(app.confirm_dialog.is_some(), "dialog didn't open");
    assert!(app.panel.is_some(), "panel closed on open");
    run(&mut app, idle());
    assert_eq!(
        ctx.memory(|m| m.top_modal_layer()).map(|l| l.id),
        Some(egui::Id::new("delete-confirm")),
        "wrong layer"
    );
    run(&mut app, click(close));
    assert!(app.panel.is_some(), "clicked through");
    let out = run(&mut app, escape());
    assert!(app.confirm_dialog.is_some() && app.panel == Some(Panel::Inspector(0)));
    run(&mut app, click(button(&out, "确定")));
    assert!(app.confirm_dialog.is_none() && app.panel == Some(Panel::Inspector(0)));
    let t = &app.st.tasks[0];
    assert!(t.history.is_empty() && !t.compare_mode && t.active_index == -1 && t.state == "idle");
}

#[test]
fn annotations_roundtrip_and_composited_payload() {
    use crate::annotate::{composite_marks, sanitize_marks, MarkItem, MarkKind};
    let d = Sandbox::new();
    let api = example();
    // Create a clean solid white 160x160 PNG as main image and another as extra ref.
    let white_path = d.0.data_dir.join("white.png");
    image::RgbaImage::from_pixel(160, 160, image::Rgba([255, 255, 255, 255]))
        .save(&white_path)
        .unwrap();
    let main_ref = import(&d.0, &white_path).unwrap();
    let extra_ref = import(&d.0, &white_path).unwrap();
    let orig_bytes = fs::read(d.0.workspace_assets_dir.join(&main_ref.asset_id)).unwrap();

    let mut t = task(main_ref.clone());
    t.marks = vec![
        MarkItem {
            id: uid(),
            kind: MarkKind::Smear,
            color: [99, 102, 241, 112],
            size: 0.16,
            points: vec![[0.2, 0.2], [0.5, 0.2], [0.2, 0.2]], // intentionally overlaps itself
            note: "沙发区域".into(),
        },
        MarkItem {
            id: uid(),
            kind: MarkKind::Brush,
            color: [22, 163, 74, 255],
            size: 0.04,
            points: vec![[0.2, 0.8], [0.8, 0.8]],
            note: String::new(),
        },
        MarkItem {
            id: uid(),
            kind: MarkKind::Pin,
            color: [255, 77, 79, 255],
            size: 0.08,
            points: vec![[0.75, 0.25]],
            note: "台灯".into(),
        },
    ];
    let mut r2 = extra_ref.clone();
    r2.marks.push(MarkItem {
        id: uid(),
        kind: MarkKind::Pin,
        color: [37, 99, 235, 255],
        size: 0.05,
        points: vec![[0.5, 0.5]],
        note: "材质参考".into(),
    });
    t.extra_refs.push(r2);
    t.prompt = "将图1标点1替换为图2标点1的材质".into();

    // 1. Flat-alpha smear check: overlapping strokes must stay at single-pass alpha (~44%)
    let mut canvas = image::RgbaImage::from_pixel(160, 160, image::Rgba([255, 255, 255, 255]));
    composite_marks(&mut canvas, &t.marks[..1]);
    let px = canvas.get_pixel(56, 32).0;
    // Expected red channel: 255*(1 - 112/255) + 99*(112/255) ≈ 186 (definitely not double-darkened ~140)
    assert!(
        (178..=194).contains(&px[0]),
        "smear should stay flat-alpha without overlap darkening, got {:?}",
        px
    );

    // 2. .xitu save & load round-trip preserves marks on both main and extra refs
    let mut st = empty_workspace_state();
    st.tasks.push(t.clone());
    let xitu = d.0.data_dir.join("marked.xitu");
    save_project_to_file(&d.0, &json!(st), &xitu).unwrap();
    let restored = load_project_from_zip(&d.0, &xitu, Some(&xitu), "").unwrap();
    assert_eq!(restored.tasks[0].marks, t.marks);
    assert_eq!(restored.tasks[0].extra_refs[0].marks, t.extra_refs[0].marks);

    // 3. Sanitize malformed marks safely
    let cleaned = sanitize_marks(Some(&json!([
        {"kind": "pin", "points": [[1.5, -0.2]], "size": 9.0, "color": [300, 0, 0]},
        {"kind": "unknown", "points": [[0.5, 0.5]]},
        {"kind": "brush", "points": []}
    ])));
    assert_eq!(cleaned.len(), 1);
    assert_eq!(cleaned[0].points[0], [1.0, 0.0]);
    assert!(cleaned[0].size <= 0.35);

    // 4. payload_refs composites marked images and leaves original asset on disk untouched
    let job = Job::new(&t, "2K", api.profiles[0].clone());
    let body = payload_refs(&d.0, &job.refs, &job.prompt, &job.size, &job.api).unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    let imgs = v["image"].as_array().unwrap();
    assert_eq!(imgs.len(), 2);
    let data_url = imgs[0].as_str().unwrap();
    let b64 = data_url.split_once("base64,").unwrap().1;
    let decoded = image::load_from_memory(&STANDARD.decode(b64).unwrap())
        .unwrap()
        .into_rgba8();
    // Brush stroke at y=0.8 (row 128) must be vivid green, not white
    let brush_px = decoded.get_pixel(80, 128).0;
    assert!(
        brush_px[1] > 140 && brush_px[0] < 60,
        "brush pixel: {:?}",
        brush_px
    );
    // Pin ring/fill near (0.75, 0.25) -> (120, 40) must differ from white
    let decoded_ref = &decoded;
    let pin_area_colored = (110..130)
        .flat_map(|x| (30..50).map(move |y| decoded_ref.get_pixel(x, y).0))
        .any(|p| p[0] > 200 && p[1] < 110 && p[2] < 110);
    assert!(pin_area_colored, "pin badge not composited");
    // Original file on disk must remain 100% unmodified
    assert_eq!(
        fs::read(d.0.workspace_assets_dir.join(&main_ref.asset_id)).unwrap(),
        orig_bytes
    );
}

#[test]
fn annotation_hit_test_drag_and_prompt_tags() {
    use crate::annotate::{
        hit_test_mark, pin_number, prompt_tag, translate_mark, MarkItem, MarkKind,
    };
    let mut marks = vec![
        MarkItem {
            id: "s1".into(),
            kind: MarkKind::Smear,
            color: [99, 102, 241, 112],
            size: 0.08,
            points: vec![[0.2, 0.2], [0.6, 0.2]],
            note: String::new(),
        },
        MarkItem {
            id: "b1".into(),
            kind: MarkKind::Brush,
            color: [255, 77, 79, 255],
            size: 0.01,
            points: vec![[0.2, 0.5], [0.6, 0.5]],
            note: "轮廓".into(),
        },
        MarkItem {
            id: "p1".into(),
            kind: MarkKind::Pin,
            color: [255, 77, 79, 255],
            size: 0.025,
            points: vec![[0.4, 0.2]],
            note: "台灯".into(),
        },
    ];
    // Pin sits on top of Smear at (0.4, 0.2) -> Pin wins hit test
    assert_eq!(hit_test_mark(&marks, [0.4, 0.2], 1.5), Some(2));
    // Smear hit away from Pin
    assert_eq!(hit_test_mark(&marks, [0.22, 0.2], 1.5), Some(0));
    // Brush hit
    assert_eq!(hit_test_mark(&marks, [0.4, 0.5], 1.5), Some(1));
    // Empty area miss
    assert_eq!(hit_test_mark(&marks, [0.9, 0.9], 1.5), None);

    assert_eq!(pin_number(&marks, 2), Some(1));
    assert_eq!(prompt_tag(&marks, 2, 0, false), "标点1（台灯）");
    assert_eq!(prompt_tag(&marks, 2, 0, true), "图1标点1（台灯）");
    assert_eq!(prompt_tag(&marks, 0, 1, true), "图2蓝紫色涂抹区域1");
    assert_eq!(prompt_tag(&marks, 1, 0, false), "红色画笔标记1（轮廓）");

    // Translate clamps cleanly inside [0.0, 1.0]
    translate_mark(&mut marks[2], 0.9, -0.5);
    assert_eq!(marks[2].points[0], [1.0, 0.0]);
}

#[test]
fn annotator_modal_end_to_end_pin_smear_brush_and_commit() {
    use crate::annotate::MarkKind;
    use egui::{Event as E, Modifiers, Pos2, RawInput};
    let d = Sandbox::new();
    let ctx = Context::default();
    let mut app = App::new(d.0.clone(), &ctx, true).unwrap();
    app.check = false;
    let src = d.source();
    app.st.tasks.push(task(src.clone()));
    // Prime the big texture so canvas renders immediately without waiting on disk worker thread
    let tex = ctx.load_texture(
        &src.asset_id,
        egui::ColorImage::filled([128, 128], egui::Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    app.cache.prime(
        &ctx,
        &src.asset_id,
        egui::ColorImage::filled([128, 128], egui::Color32::WHITE),
    );
    let _ = tex;

    let mut frame = eframe::Frame::_new_kittest();
    let mk_input = |events| RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(1280., 820.),
        )),
        events,
        ..Default::default()
    };
    let mut run = |app: &mut App, events| {
        ctx.run(mk_input(events), |ctx| {
            eframe::App::update(app, ctx, &mut frame)
        })
    };
    let click_at = |pos| {
        vec![
            E::PointerMoved(pos),
            E::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            E::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let find_text = |out: &egui::FullOutput, label: &str| {
        out.shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("text not found: {label}"))
    };

    // Wait briefly so Cache worker loads the 2560 texture once annotator opens
    run(&mut app, vec![]);
    let out = run(&mut app, vec![]);
    let open_btn = find_text(&out, "标点");
    run(&mut app, click_at(open_btn));
    assert!(app.annotator.is_some(), "annotator modal should open");

    // Pump a few frames for background texture decode
    run(&mut app, vec![]);
    for _ in 0..15 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        run(&mut app, vec![]);
    }

    // Click inside canvas center (~470, 380) in default 「选择」 mode to place Pin 1
    let canvas_pt = egui::pos2(470., 380.);
    run(&mut app, vec![E::PointerMoved(canvas_pt)]);
    run(
        &mut app,
        vec![
            E::PointerMoved(canvas_pt),
            E::PointerButton {
                pos: canvas_pt,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    let mut out = run(
        &mut app,
        vec![
            E::PointerMoved(canvas_pt),
            E::PointerButton {
                pos: canvas_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    let texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(format!(
                "{}@{:?}",
                t.galley.text(),
                t.visual_bounding_rect().center()
            )),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|s| s.starts_with("标点 1")),
        "Pin 1 not placed! texts={:?}",
        texts
    );

    // Switch to 「涂抹」 and draw a stroke
    let smear_btn = find_text(&out, "涂抹");
    run(&mut app, click_at(smear_btn));
    let p1 = egui::pos2(410., 350.);
    let p2 = egui::pos2(520., 360.);
    run(
        &mut app,
        vec![
            E::PointerMoved(p1),
            E::PointerButton {
                pos: p1,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    run(&mut app, vec![E::PointerMoved(p2)]);
    out = run(
        &mut app,
        vec![
            E::PointerMoved(p2),
            E::PointerButton {
                pos: p2,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );

    // Switch to 「画笔」 and draw a stroke
    let brush_btn = find_text(&out, "画笔");
    run(&mut app, click_at(brush_btn));
    let b1 = egui::pos2(430., 440.);
    let b2 = egui::pos2(510., 460.);
    run(
        &mut app,
        vec![
            E::PointerMoved(b1),
            E::PointerButton {
                pos: b1,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    run(&mut app, vec![E::PointerMoved(b2)]);
    out = run(
        &mut app,
        vec![
            E::PointerMoved(b2),
            E::PointerButton {
                pos: b2,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );

    // Insert prompt tag for a mark and click 「完成」
    let insert_btn = find_text(&out, "插词");
    out = run(&mut app, click_at(insert_btn));
    let done_btn = find_text(&out, "完成");
    run(&mut app, click_at(done_btn));

    assert!(app.annotator.is_none(), "annotator modal should close");
    let t = &app.st.tasks[0];
    assert_eq!(t.marks.len(), 3, "expected Pin + Smear + Brush");
    assert_eq!(t.marks[0].kind, MarkKind::Pin);
    assert_eq!(t.marks[1].kind, MarkKind::Smear);
    assert_eq!(t.marks[2].kind, MarkKind::Brush);
    assert!(!t.prompt.is_empty(), "prompt tag should be inserted");
}
