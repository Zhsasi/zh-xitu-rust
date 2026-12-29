use crate::{annotate::composite_marks, config::*, relay::JobRef, workspace::*};
use eframe::egui;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use std::{
    collections::HashMap,
    fs,
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
pub fn uid() -> String {
    Uuid::new_v4().to_string()
}
pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn active(t: &TaskItem) -> Option<&HistoryItem> {
    t.history.get(t.active_index as usize)
}
pub fn task(r: ExtraRef) -> TaskItem {
    TaskItem {
        id: uid(),
        file_name: r.file_name,
        mime: r.mime,
        src_asset_id: r.asset_id,
        marks: r.marks,
        extra_refs: vec![],
        prompt: String::new(),
        checked: true,
        state: "idle".into(),
        msg: String::new(),
        history: vec![],
        active_index: -1,
        next_version: 1,
        last_generated_prompt: String::new(),
        suppress_auto_check: false,
        compare_mode: false,
        compare_pos: 50.,
    }
}
pub fn primary(t: &TaskItem) -> ExtraRef {
    ExtraRef {
        id: uid(),
        asset_id: t.src_asset_id.clone(),
        file_name: t.file_name.clone(),
        mime: t.mime.clone(),
        marks: t.marks.clone(),
    }
}
fn reader(path: &Path) -> Result<ImageReader<BufReader<fs::File>>, String> {
    let mut r = ImageReader::open(path)
        .map_err(err)?
        .with_guessed_format()
        .map_err(err)?;
    let mut l = image::Limits::default();
    l.max_alloc = Some(320 << 20);
    l.max_image_width = Some(32768);
    l.max_image_height = Some(32768);
    r.limits(l);
    Ok(r)
}
fn validate(w: u32, h: u32) -> Result<(), String> {
    if w == 0
        || h == 0
        || (w as u64) * h as u64 > 36_000_000
        || (w.max(h) as u64) > 16 * (w.min(h) as u64)
    {
        return Err("图片需要不超过 3600 万像素，长宽比在 1:16 到 16:1 之间".into());
    }
    Ok(())
}
fn decode(path: &Path) -> Result<DynamicImage, String> {
    let mut d = reader(path)?.into_decoder().map_err(err)?;
    let (w, h) = d.dimensions();
    validate(w, h)?;
    let rot = d
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(d).map_err(err)?;
    img.apply_orientation(rot);
    Ok(img)
}
pub fn import(p: &AppPaths, path: &Path) -> Result<ExtraRef, String> {
    let size = fs::metadata(path).map_err(err)?.len();
    if size == 0 || size > 128 << 20 {
        return Err("文件为空或超过 128 MiB".into());
    }
    let r = reader(path)?;
    let ext = match r.format() {
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Bmp) => "bmp",
        Some(ImageFormat::WebP) => "webp",
        _ => return Err("请选择 JPG / PNG / WebP / BMP".into()),
    };
    let (w, h) = r.into_dimensions().map_err(err)?;
    validate(w, h)?;
    let id = format!("{}.{ext}", uid());
    fs::create_dir_all(&p.workspace_assets_dir).map_err(err)?;
    let dst = p.workspace_assets_dir.join(&id);
    let mut input = fs::File::open(path).map_err(err)?;
    let mut output = fs::File::create_new(&dst).map_err(err)?;
    if std::io::copy(&mut input, &mut output)
        .and_then(|n| {
            output.sync_all()?;
            Ok(n)
        })
        .map_err(err)?
        != size
    {
        return Err("源文件已改变".into());
    }
    Ok(ExtraRef {
        id: uid(),
        asset_id: id,
        file_name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        mime: mime_by_ext(ext).unwrap().into(),
        marks: vec![],
    })
}
fn decode_clip_image(mut decoder: impl ImageDecoder) -> Result<DynamicImage, String> {
    let (w, h) = decoder.dimensions();
    validate(w, h)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(320 << 20);
    decoder.set_limits(limits).map_err(err)?;
    DynamicImage::from_decoder(decoder).map_err(err)
}
// A group must keep its original order and main image, or not be added at all.
pub fn import_file_set(p: &AppPaths, files: Vec<PathBuf>) -> Result<Vec<ExtraRef>, String> {
    let mut refs: Vec<ExtraRef> = vec![];
    for file in files {
        match import(p, &file) {
            Ok(r) => refs.push(r),
            Err(e) => {
                for r in refs {
                    let _ = fs::remove_file(p.workspace_assets_dir.join(r.asset_id));
                }
                return Err(format!("{}：{e}，本次未添加", file.display()));
            }
        }
    }
    Ok(refs)
}
pub struct ClipImport {
    pub images: Vec<ExtraRef>,
    pub preview: Option<egui::ColorImage>,
}
pub fn import_clip(
    p: &AppPaths,
    clip: crate::native::Clip,
    capacity: usize,
) -> Result<ClipImport, String> {
    use crate::native::Clip;
    use std::io::Cursor;
    if capacity == 0 {
        return Err("没有可添加参考图的位置".into());
    }
    let img = match clip {
        Clip::Files(files) => {
            if files.is_empty() || files.len() > capacity {
                return Err(format!("最多可粘贴 {capacity} 张图片"));
            }
            let refs = import_file_set(p, files)?;
            return Ok(ClipImport {
                images: refs,
                preview: None,
            });
        }
        Clip::Png(bytes) => decode_clip_image(
            image::codecs::png::PngDecoder::new(Cursor::new(bytes)).map_err(err)?,
        )?,
        Clip::Dib(bytes) => decode_clip_image(
            image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes))
                .map_err(err)?,
        )?,
    };
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(err)?;
    if png.len() > 128 << 20 {
        return Err("粘贴图片超过 128 MiB，请先缩小".into());
    }
    let asset_id = format!("{}.png", uid());
    atomic_write_bytes(&p.workspace_assets_dir.join(&asset_id), &png)?;
    Ok(ClipImport {
        preview: Some(thumbnail(img, PREVIEW_SIDE)),
        images: vec![ExtraRef {
            id: uid(),
            asset_id,
            file_name: format!(
                "粘贴图片_{}.png",
                chrono::Local::now().format("%Y%m%d_%H%M%S")
            ),
            mime: "image/png".into(),
            marks: vec![],
        }],
    })
}
pub fn export(p: &AppPaths, st: &WorkspaceState, dir: &Path, all: bool) -> Result<usize, String> {
    let mut n = 0;
    for t in &st.tasks {
        for (idx, h) in t.history.iter().enumerate() {
            if !all && idx as i32 != t.active_index {
                continue;
            }
            let base = Path::new(&t.file_name)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .take(90)
                .map(|c| {
                    if c.is_control() || "<>:\"/\\|?*".contains(c) {
                        '_'
                    } else {
                        c
                    }
                })
                .collect::<String>();
            let mut file = fs::File::open(p.workspace_assets_dir.join(&h.asset_id)).map_err(err)?;
            let ext = h.asset_id.rsplit_once('.').ok_or("无效成图")?.1;
            for i in 0u32.. {
                let suffix = if i == 0 {
                    String::new()
                } else {
                    format!("_{i}")
                };
                let dest = dir.join(format!("{base}_洗图_v{}{suffix}.{ext}", h.version));
                match fs::File::create_new(&dest) {
                    Ok(mut f) => {
                        if let Err(e) = std::io::copy(&mut file, &mut f).and_then(|_| f.sync_all())
                        {
                            drop(f);
                            let _ = fs::remove_file(dest);
                            return Err(err(e));
                        }
                        n += 1;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(err(e)),
                }
            }
        }
    }
    Ok(n)
}
// Stream the original bytes directly into one JSON request allocation; no intermediate data URLs.
// When an image carries non-empty marks, composite them at high resolution on the fly without
// altering the stored original asset.
#[cfg(test)]
pub fn payload(
    p: &AppPaths,
    refs: &[String],
    prompt: &str,
    size: &str,
    profile: &ApiProfile,
) -> Result<Vec<u8>, String> {
    let wrapped: Vec<JobRef> = refs
        .iter()
        .map(|id| JobRef {
            asset_id: id.clone(),
            marks: vec![],
        })
        .collect();
    payload_refs(p, &wrapped, prompt, size, profile)
}

pub fn payload_refs(
    p: &AppPaths,
    refs: &[JobRef],
    prompt: &str,
    size: &str,
    profile: &ApiProfile,
) -> Result<Vec<u8>, String> {
    if refs.is_empty()
        || refs.len() > MAX_REF_IMAGES
        || prompt.trim().is_empty()
        || !matches!(size, "1K" | "1.5K" | "2K")
    {
        return Err("请检查提示词、尺寸与参考图数量".into());
    }
    let mut files = vec![];
    let mut total = 0;
    for r in refs {
        let id = &r.asset_id;
        if !is_valid_asset_id(id) {
            return Err("无效图片路径".into());
        }
        let path = p.workspace_assets_dir.join(id);
        let len = fs::metadata(&path).map_err(err)?.len();
        let (w, h) = reader(&path)?.into_dimensions().map_err(err)?;
        validate(w, h)?;
        let mime = mime_by_ext(id.rsplit_once('.').unwrap().1).unwrap();
        total += len;
        files.push((path, len, mime, &r.marks));
    }
    for pass in 0..2 {
        let mut buf=serde_json::to_vec(&serde_json::json!({"model":profile.model,"prompt":prompt,"size":size,"output_format":"png","response_format":"b64_json","watermark":profile.watermark})).map_err(err)?;
        buf.pop();
        buf.extend_from_slice(b",\"image\":");
        buf.reserve((total * 4 / 3).min(52 << 20) as usize + 512);
        if files.len() > 1 {
            buf.push(b'[')
        }
        for (i, (path, len, mime, marks)) in files.iter().enumerate() {
            if i > 0 {
                buf.push(b',')
            }
            let has_marks = !marks.is_empty();
            let compress = pass > 0 || *len > 29_000_000 || (total > 31 << 20 && *len > 2_750_000);
            if has_marks {
                let img = decode(path)?;
                let max_side = if pass == 0 { 2560 } else { 1920 };
                let mut rgba = if compress || img.width().max(img.height()) > max_side {
                    img.thumbnail(max_side.min(img.width()), max_side.min(img.height()))
                        .into_rgba8()
                } else {
                    img.into_rgba8()
                };
                composite_marks(&mut rgba, marks);
                let use_jpeg = compress || (rgba.width() as u64 * rgba.height() as u64) > 5_000_000;
                write!(
                    buf,
                    "\"data:{};base64,",
                    if use_jpeg { "image/jpeg" } else { "image/png" }
                )
                .map_err(err)?;
                let mut b64 = base64::write::EncoderWriter::new(
                    &mut buf,
                    &base64::engine::general_purpose::STANDARD,
                );
                if use_jpeg {
                    for pixel in rgba.pixels_mut() {
                        let a = pixel[3] as u16;
                        for c in &mut pixel.0[..3] {
                            *c = (((*c as u16) * a + 255 * (255 - a)) / 255) as u8
                        }
                    }
                    image::codecs::jpeg::JpegEncoder::new_with_quality(
                        &mut b64,
                        if pass == 0 { 93 } else { 88 },
                    )
                    .encode_image(&DynamicImage::ImageRgba8(rgba).into_rgb8())
                    .map_err(err)?;
                } else {
                    image::codecs::png::PngEncoder::new(&mut b64)
                        .write_image(
                            rgba.as_raw(),
                            rgba.width(),
                            rgba.height(),
                            image::ExtendedColorType::Rgba8,
                        )
                        .map_err(err)?;
                }
                b64.finish().map_err(err)?;
                drop(b64);
            } else {
                write!(
                    buf,
                    "\"data:{};base64,",
                    if compress { "image/jpeg" } else { mime }
                )
                .map_err(err)?;
                let mut b64 = base64::write::EncoderWriter::new(
                    &mut buf,
                    &base64::engine::general_purpose::STANDARD,
                );
                if compress {
                    let side = if pass == 0 { 2560 } else { 1920 };
                    let img = decode(path)?;
                    let mut rgb = img
                        .thumbnail(side.min(img.width()), side.min(img.height()))
                        .into_rgba8();
                    drop(img);
                    for pixel in rgb.pixels_mut() {
                        let a = pixel[3] as u16;
                        for c in &mut pixel.0[..3] {
                            *c = (((*c as u16) * a + 255 * (255 - a)) / 255) as u8
                        }
                    }
                    image::codecs::jpeg::JpegEncoder::new_with_quality(
                        &mut b64,
                        if pass == 0 { 92 } else { 88 },
                    )
                    .encode_image(&DynamicImage::ImageRgba8(rgb).into_rgb8())
                    .map_err(err)?;
                } else {
                    let f = fs::File::open(path).map_err(err)?;
                    if std::io::copy(&mut f.take(*len + 1), &mut b64).map_err(err)? != *len {
                        return Err("读取图片不完整".into());
                    }
                }
                b64.finish().map_err(err)?;
                drop(b64);
            }
            buf.push(b'"');
            if buf.len() > 52 << 20 {
                break;
            }
        }
        if files.len() > 1 {
            buf.push(b']')
        }
        buf.push(b'}');
        if buf.len() <= 52 << 20 {
            return Ok(buf);
        }
    }
    Err("压缩后请求仍超过 52 MiB，请减少参考图".into())
}

const PREVIEW_SIDE: u32 = 384;
fn thumbnail(im: DynamicImage, side: u32) -> egui::ColorImage {
    let img = if im.width().max(im.height()) > side {
        im.thumbnail(side, side)
    } else {
        im
    }
    .into_rgba8();
    egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    )
}
type Key = (String, u32);
type Preview = (Key, Result<egui::ColorImage, String>);
pub struct Cache {
    tx: std::sync::mpsc::SyncSender<Key>,
    rx: std::sync::mpsc::Receiver<Preview>,
    items: HashMap<Key, (u64, Option<Result<egui::TextureHandle, String>>)>,
    tick: u64,
    texture_bytes: usize,
}
impl Cache {
    pub fn new(dir: PathBuf, ctx: egui::Context) -> Self {
        let (tx, jobs) = std::sync::mpsc::sync_channel::<Key>(16);
        let (results, rx) = std::sync::mpsc::sync_channel(3);
        std::thread::spawn(move || {
            while let Ok(key) = jobs.recv() {
                let (path, side) = (&key.0, key.1);
                let result = decode(&dir.join(path)).map(|im| thumbnail(im, side));
                if results.send((key, result)).is_err() {
                    break;
                }
                ctx.request_repaint()
            }
        });
        Self {
            tx,
            rx,
            items: HashMap::new(),
            tick: 0,
            texture_bytes: 0,
        }
    }
    // A clipboard bitmap was already decoded on the worker. Publish its thumbnail
    // with the task, so the first visible frame need not reload the saved PNG.
    pub fn prime(&mut self, ctx: &egui::Context, id: &str, image: egui::ColorImage) {
        let tex = ctx.load_texture(id, image, egui::TextureOptions::LINEAR);
        self.texture_bytes += tex.byte_size();
        self.items
            .insert((id.to_owned(), PREVIEW_SIDE), (self.tick, Some(Ok(tex))));
    }
    pub fn pump(&mut self, ctx: &egui::Context, scrolling: bool) {
        self.tick += 1;
        // Spread texture uploads across frames during wheel motion.
        for (k, r) in self
            .rx
            .try_iter()
            .take(if scrolling { 1 } else { usize::MAX })
        {
            if let Some(item) = self.items.get_mut(&k) {
                item.1 = Some(r.map(|im| {
                    let tex = ctx.load_texture(&k.0, im, egui::TextureOptions::LINEAR);
                    self.texture_bytes += tex.byte_size();
                    tex
                }));
            }
        }
        // Most frames have no incoming textures: don't lock the texture manager or clone
        // hundreds of asset IDs until the cache actually needs to evict something.
        if self.texture_bytes <= 96 << 20 && self.items.len() <= 220 {
            return;
        }
        let mut candidates = vec![];
        for (k, (age, v)) in &self.items {
            if let Some(entry) = v {
                if self.tick > *age + 1 {
                    let bytes = entry.as_ref().map_or(0, |tex| tex.byte_size());
                    candidates.push((*age, k.clone(), bytes))
                }
            }
        }
        candidates.sort_unstable();
        for (_, k, b) in candidates {
            if self.texture_bytes <= 96 << 20 && self.items.len() <= 220 {
                break;
            }
            self.items.remove(&k);
            self.texture_bytes -= b
        }
    }
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        id: &str,
        rect: egui::Rect,
        clip: egui::Rect,
        big: bool,
    ) -> Option<egui::Rect> {
        if !ui.is_rect_visible(clip) {
            return None;
        }
        let key = (id.to_string(), if big { 2560 } else { PREVIEW_SIDE });
        let paint = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        if !self.items.contains_key(&key) && self.tx.try_send(key.clone()).is_ok() {
            self.items.insert(key.clone(), (self.tick, None));
        }
        if let Some((age, v)) = self.items.get_mut(&key) {
            *age = self.tick;
            match v {
                Some(Ok(tex)) => {
                    let s = tex.size_vec2();
                    let zoom = (rect.width() / s.x).min(rect.height() / s.y);
                    let drawn = egui::Rect::from_center_size(rect.center(), s * zoom);
                    paint.image(
                        tex.id(),
                        drawn,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                    return Some(drawn);
                }
                Some(Err(_)) => {
                    paint.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "无法预览",
                        egui::FontId::proportional(13.),
                        egui::Color32::LIGHT_RED,
                    );
                    return None;
                }
                None => {}
            }
        }
        paint.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "加载中…",
            egui::FontId::proportional(12.),
            egui::Color32::GRAY,
        );
        None
    }
}
