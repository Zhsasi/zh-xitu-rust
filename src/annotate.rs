use crate::config::truncate_chars;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const MAX_MARKS_PER_IMAGE: usize = 300;
pub const MAX_POINTS_PER_STROKE: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarkKind {
    /// 「选择」工具：点击打序号标点 (1, 2, 3...)，支持选中拖动/删除
    Pin,
    /// 「涂抹」工具：半透明高亮选区蒙版（统一透明度不叠色）
    Smear,
    /// 「画笔」工具：实心自由线条/圈选/草图
    Brush,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkItem {
    pub id: String,
    pub kind: MarkKind,
    pub color: [u8; 4],
    /// Normalized relative to min(width, height).
    pub size: f32,
    /// Normalized coordinates in [0.0, 1.0].
    pub points: Vec<[f32; 2]>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

pub const PALETTE: [([u8; 3], &str); 7] = [
    ([255, 77, 79], "红"),
    ([99, 102, 241], "蓝紫"),
    ([37, 99, 235], "蓝"),
    ([22, 163, 74], "绿"),
    ([245, 158, 11], "黄"),
    ([255, 255, 255], "白"),
    ([24, 24, 27], "黑"),
];

pub fn color_name(rgb: [u8; 3]) -> &'static str {
    PALETTE
        .iter()
        .min_by_key(|(c, _)| {
            let dr = c[0] as i32 - rgb[0] as i32;
            let dg = c[1] as i32 - rgb[1] as i32;
            let db = c[2] as i32 - rgb[2] as i32;
            dr * dr + dg * dg + db * db
        })
        .map_or("", |(_, name)| *name)
}

pub fn default_size(kind: MarkKind) -> f32 {
    match kind {
        MarkKind::Pin => 0.022,
        MarkKind::Smear => 0.070,
        MarkKind::Brush => 0.0085,
    }
}

pub fn default_color(kind: MarkKind) -> [u8; 4] {
    match kind {
        MarkKind::Pin => [255, 77, 79, 255],
        MarkKind::Smear => [99, 102, 241, 112],
        MarkKind::Brush => [255, 77, 79, 255],
    }
}

pub fn is_light_rgb(rgb: [u8; 3]) -> bool {
    let luma = 0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32;
    luma > 185.0
}

pub fn pin_number(marks: &[MarkItem], idx: usize) -> Option<usize> {
    if marks.get(idx)?.kind != MarkKind::Pin {
        return None;
    }
    Some(
        marks[..=idx]
            .iter()
            .filter(|m| m.kind == MarkKind::Pin)
            .count(),
    )
}

pub fn kind_ordinal(marks: &[MarkItem], idx: usize) -> usize {
    let Some(target) = marks.get(idx) else {
        return 0;
    };
    marks[..=idx]
        .iter()
        .filter(|m| m.kind == target.kind)
        .count()
}

pub fn mark_summary(marks: &[MarkItem]) -> (usize, usize, usize) {
    let mut pins = 0;
    let mut smears = 0;
    let mut brushes = 0;
    for m in marks {
        match m.kind {
            MarkKind::Pin => pins += 1,
            MarkKind::Smear => smears += 1,
            MarkKind::Brush => brushes += 1,
        }
    }
    (pins, smears, brushes)
}

/// Build a concise prompt reference tag for a mark, e.g. `标点1` or `图1蓝紫涂抹区域`.
pub fn prompt_tag(marks: &[MarkItem], idx: usize, image_index: usize, multi_image: bool) -> String {
    let Some(m) = marks.get(idx) else {
        return String::new();
    };
    let prefix = if multi_image {
        format!("图{}", image_index + 1)
    } else {
        String::new()
    };
    let ord = kind_ordinal(marks, idx);
    let cname = color_name([m.color[0], m.color[1], m.color[2]]);
    let base = match m.kind {
        MarkKind::Pin => format!("{prefix}标点{ord}"),
        MarkKind::Smear => format!("{prefix}{cname}色涂抹区域{ord}"),
        MarkKind::Brush => format!("{prefix}{cname}色画笔标记{ord}"),
    };
    let note = m.note.trim();
    if note.is_empty() {
        base
    } else {
        format!("{base}（{note}）")
    }
}

pub fn mark_bounds(m: &MarkItem) -> Option<([f32; 2], [f32; 2])> {
    let first = *m.points.first()?;
    let (mut min_x, mut min_y) = (first[0], first[1]);
    let (mut max_x, mut max_y) = (first[0], first[1]);
    for &[x, y] in &m.points[1..] {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    Some(([min_x, min_y], [max_x, max_y]))
}

pub fn translate_mark(m: &mut MarkItem, dx: f32, dy: f32) {
    let Some((min_p, max_p)) = mark_bounds(m) else {
        return;
    };
    let clamped_dx = dx.clamp(-min_p[0], 1.0 - max_p[0]);
    let clamped_dy = dy.clamp(-min_p[1], 1.0 - max_p[1]);
    for p in &mut m.points {
        p[0] = (p[0] + clamped_dx).clamp(0.0, 1.0);
        p[1] = (p[1] + clamped_dy).clamp(0.0, 1.0);
    }
}

/// Hit-test marks in reverse draw order (Pins first on top, then Brush, then Smear).
/// Coordinates `pos` are normalized [0, 1]; `aspect` is image `width / height`.
pub fn hit_test_mark(marks: &[MarkItem], pos: [f32; 2], aspect: f32) -> Option<usize> {
    let aspect = aspect.max(0.01);
    let sx = if aspect >= 1.0 { aspect } else { 1.0 };
    let sy = if aspect >= 1.0 { 1.0 } else { 1.0 / aspect };
    let to_short = |p: [f32; 2]| [p[0] * sx, p[1] * sy];
    let q = to_short(pos);

    // Check Pins first (top layer)
    for (i, m) in marks.iter().enumerate().rev() {
        if m.kind != MarkKind::Pin {
            continue;
        }
        if let Some(&c) = m.points.first() {
            let p = to_short(c);
            let r = (m.size * 1.35).max(0.026);
            let dx = q[0] - p[0];
            let dy = q[1] - p[1];
            if dx * dx + dy * dy <= r * r {
                return Some(i);
            }
        }
    }
    // Check Brush next
    for (i, m) in marks.iter().enumerate().rev() {
        if m.kind != MarkKind::Brush {
            continue;
        }
        let tol = (m.size * 0.65).max(0.018);
        if hit_polyline(&m.points, q, to_short, tol) {
            return Some(i);
        }
    }
    // Check Smear last
    for (i, m) in marks.iter().enumerate().rev() {
        if m.kind != MarkKind::Smear {
            continue;
        }
        let tol = (m.size * 0.55).max(0.022);
        if hit_polyline(&m.points, q, to_short, tol) {
            return Some(i);
        }
    }
    None
}

fn hit_polyline(
    pts: &[[f32; 2]],
    q: [f32; 2],
    to_short: impl Fn([f32; 2]) -> [f32; 2],
    tol: f32,
) -> bool {
    if pts.is_empty() {
        return false;
    }
    let tol2 = tol * tol;
    if pts.len() == 1 {
        let a = to_short(pts[0]);
        let dx = q[0] - a[0];
        let dy = q[1] - a[1];
        return dx * dx + dy * dy <= tol2;
    }
    for w in pts.windows(2) {
        let a = to_short(w[0]);
        let b = to_short(w[1]);
        if dist_sq_to_segment(q, a, b) <= tol2 {
            return true;
        }
    }
    false
}

fn dist_sq_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-10 {
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        return dx * dx + dy * dy;
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let cx = a[0] + abx * t;
    let cy = a[1] + aby * t;
    let dx = p[0] - cx;
    let dy = p[1] - cy;
    dx * dx + dy * dy
}

pub fn sanitize_marks(raw: Option<&Value>) -> Vec<MarkItem> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr.iter().take(MAX_MARKS_PER_IMAGE) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let kind = match obj.get("kind").and_then(|v| v.as_str()) {
            Some("pin") => MarkKind::Pin,
            Some("smear") => MarkKind::Smear,
            Some("brush") => MarkKind::Brush,
            _ => continue,
        };
        let mut points = Vec::new();
        if let Some(pts) = obj.get("points").and_then(|v| v.as_array()) {
            let limit = if kind == MarkKind::Pin {
                1
            } else {
                MAX_POINTS_PER_STROKE
            };
            for p in pts.iter().take(limit) {
                if let Some(pair) = p.as_array().filter(|a| a.len() >= 2) {
                    if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                        if x.is_finite() && y.is_finite() {
                            points.push([(x as f32).clamp(0.0, 1.0), (y as f32).clamp(0.0, 1.0)]);
                        }
                    }
                }
            }
        }
        if points.is_empty() {
            continue;
        }
        let default_c = default_color(kind);
        let color = obj
            .get("color")
            .and_then(|v| v.as_array())
            .filter(|a| a.len() >= 3)
            .map(|a| {
                [
                    a[0].as_u64().unwrap_or(default_c[0] as u64).min(255) as u8,
                    a[1].as_u64().unwrap_or(default_c[1] as u64).min(255) as u8,
                    a[2].as_u64().unwrap_or(default_c[2] as u64).min(255) as u8,
                    a.get(3)
                        .and_then(|v| v.as_u64())
                        .unwrap_or(default_c[3] as u64)
                        .min(255) as u8,
                ]
            })
            .unwrap_or(default_c);
        let size = obj
            .get("size")
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite())
            .map(|v| (v as f32).clamp(0.002, 0.35))
            .unwrap_or_else(|| default_size(kind));
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 80))
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let note = obj
            .get("note")
            .and_then(|v| v.as_str())
            .map(|s| truncate_chars(s.trim(), 120))
            .unwrap_or_default();
        out.push(MarkItem {
            id,
            kind,
            color,
            size,
            points,
            note,
        });
    }
    out
}

// ---------- High-Resolution CPU Compositing Engine ----------

/// Composite all marks (Smear -> Brush -> Pin) onto `img` in place.
/// Smear marks use a flat-alpha coverage mask per mark so overlapping strokes
/// remain cleanly translucent without blotching, matching Doubao's mask aesthetic.
pub fn composite_marks(img: &mut RgbaImage, marks: &[MarkItem]) {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || marks.is_empty() {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    let short = wf.min(hf);

    // 1. Smear layer (each smear mark rasterized to a coverage mask and composited flat-alpha)
    let mut mask: Vec<u8> = Vec::new();
    for m in marks.iter().filter(|m| m.kind == MarkKind::Smear) {
        let radius = (m.size * short * 0.5).max(1.5);
        if mask.is_empty() {
            mask.resize((w as usize) * (h as usize), 0);
        } else {
            mask.fill(0);
        }
        rasterize_polyline_mask(&mut mask, w, h, &m.points, radius);
        let alpha = (m.color[3] as f32 / 255.0).clamp(0.15, 0.72);
        blend_mask(img, &mask, [m.color[0], m.color[1], m.color[2]], alpha);
    }

    // 2. Brush layer (crisp anti-aliased solid strokes)
    for m in marks.iter().filter(|m| m.kind == MarkKind::Brush) {
        let radius = (m.size * short * 0.5).max(1.0);
        let alpha = m.color[3] as f32 / 255.0;
        let rgb = [m.color[0], m.color[1], m.color[2]];
        if m.points.len() == 1 {
            let p = [m.points[0][0] * wf, m.points[0][1] * hf];
            draw_aa_disc(img, p[0], p[1], radius, rgb, alpha);
        } else {
            for seg in m.points.windows(2) {
                let a = [seg[0][0] * wf, seg[0][1] * hf];
                let b = [seg[1][0] * wf, seg[1][1] * hf];
                draw_aa_capsule(img, a, b, radius, rgb, alpha);
            }
        }
    }

    // 3. Pin layer (numbered circular badges with subtle drop shadow, crisp ring, vector digits)
    let mut pin_num = 0usize;
    for m in marks.iter().filter(|m| m.kind == MarkKind::Pin) {
        pin_num += 1;
        let Some(&pt) = m.points.first() else {
            continue;
        };
        let cx = pt[0] * wf;
        let cy = pt[1] * hf;
        let radius = (m.size * short).clamp(11.0, short * 0.12);
        let ring = (radius * 0.16).clamp(1.6, 5.0);
        let rgb = [m.color[0], m.color[1], m.color[2]];
        let light = is_light_rgb(rgb);
        let border_rgb = if light { [28, 32, 44] } else { [255, 255, 255] };
        let text_rgb = if light { [24, 24, 27] } else { [255, 255, 255] };

        // Soft drop shadow
        draw_aa_disc(
            img,
            cx,
            cy + radius * 0.14,
            radius + ring * 1.35,
            [0, 0, 0],
            0.28,
        );
        // Outer crisp ring
        draw_aa_disc(img, cx, cy, radius + ring, border_rgb, 0.98);
        // Badge fill
        draw_aa_disc(img, cx, cy, radius, rgb, 1.0);
        // Vector digits
        draw_pin_number(img, cx, cy, radius, pin_num, text_rgb);
    }
}

/// Rasterize only the smear marks into a standalone RGBA overlay buffer (used by the interactive
/// editor canvas for uniform flat-alpha translucent rendering with zero bead artifacts).
pub fn render_smear_overlay(w: u32, h: u32, marks: &[MarkItem]) -> Vec<u8> {
    let mut rgba = RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 0]));
    if w == 0 || h == 0 {
        return rgba.into_raw();
    }
    let short = (w as f32).min(h as f32);
    let mut mask = vec![0u8; (w as usize) * (h as usize)];
    for m in marks.iter().filter(|m| m.kind == MarkKind::Smear) {
        mask.fill(0);
        let radius = (m.size * short * 0.5).max(1.5);
        rasterize_polyline_mask(&mut mask, w, h, &m.points, radius);
        let alpha = (m.color[3] as f32 / 255.0).clamp(0.15, 0.72);
        blend_mask_rgba(
            &mut rgba,
            &mask,
            [m.color[0], m.color[1], m.color[2]],
            alpha,
        );
    }
    rgba.into_raw()
}

fn rasterize_polyline_mask(mask: &mut [u8], w: u32, h: u32, pts: &[[f32; 2]], radius: f32) {
    if pts.is_empty() {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    if pts.len() == 1 {
        let p = [pts[0][0] * wf, pts[0][1] * hf];
        stamp_capsule_mask(mask, w, h, p, p, radius);
        return;
    }
    for seg in pts.windows(2) {
        let a = [seg[0][0] * wf, seg[0][1] * hf];
        let b = [seg[1][0] * wf, seg[1][1] * hf];
        stamp_capsule_mask(mask, w, h, a, b, radius);
    }
}

fn stamp_capsule_mask(mask: &mut [u8], w: u32, h: u32, a: [f32; 2], b: [f32; 2], radius: f32) {
    let feather = (radius * 0.14).clamp(1.0, 2.5);
    let pad = radius + feather + 1.0;
    let x0 = (a[0].min(b[0]) - pad).floor().max(0.0) as u32;
    let y0 = (a[1].min(b[1]) - pad).floor().max(0.0) as u32;
    let x1 = (a[0].max(b[0]) + pad).ceil().min((w - 1) as f32) as u32;
    let y1 = (a[1].max(b[1]) + pad).ceil().min((h - 1) as f32) as u32;
    if x0 > x1 || y0 > y1 {
        return;
    }
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    let outer = radius + feather;
    let outer2 = outer * outer;
    let inner = (radius - feather).max(0.0);
    let inner2 = inner * inner;
    let span = (outer - inner).max(1e-4);

    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        let row = (y as usize) * (w as usize);
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d2 = if len2 <= 1e-6 {
                let dx = px - a[0];
                let dy = py - a[1];
                dx * dx + dy * dy
            } else {
                let t = (((px - a[0]) * abx + (py - a[1]) * aby) / len2).clamp(0.0, 1.0);
                let cx = a[0] + abx * t;
                let cy = a[1] + aby * t;
                let dx = px - cx;
                let dy = py - cy;
                dx * dx + dy * dy
            };
            if d2 >= outer2 {
                continue;
            }
            let cov = if d2 <= inner2 {
                255u8
            } else {
                let d = d2.sqrt();
                (((outer - d) / span).clamp(0.0, 1.0) * 255.0).round() as u8
            };
            let cell = &mut mask[row + x as usize];
            if cov > *cell {
                *cell = cov;
            }
        }
    }
}

fn blend_mask(img: &mut RgbaImage, mask: &[u8], rgb: [u8; 3], alpha: f32) {
    let raw = img.as_mut();
    for (i, &cov) in mask.iter().enumerate() {
        if cov == 0 {
            continue;
        }
        let a = (cov as f32 / 255.0) * alpha;
        let inv = 1.0 - a;
        let base = i * 4;
        raw[base] = (raw[base] as f32 * inv + rgb[0] as f32 * a).round() as u8;
        raw[base + 1] = (raw[base + 1] as f32 * inv + rgb[1] as f32 * a).round() as u8;
        raw[base + 2] = (raw[base + 2] as f32 * inv + rgb[2] as f32 * a).round() as u8;
        raw[base + 3] = raw[base + 3].max((a * 255.0).round() as u8);
    }
}

fn blend_mask_rgba(img: &mut RgbaImage, mask: &[u8], rgb: [u8; 3], alpha: f32) {
    let raw = img.as_mut();
    for (i, &cov) in mask.iter().enumerate() {
        if cov == 0 {
            continue;
        }
        let sa = (cov as f32 / 255.0) * alpha;
        let base = i * 4;
        let da = raw[base + 3] as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 1e-5 {
            continue;
        }
        for c in 0..3 {
            let sc = rgb[c] as f32;
            let dc = raw[base + c] as f32;
            raw[base + c] = ((sc * sa + dc * da * (1.0 - sa)) / out_a).round() as u8;
        }
        raw[base + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, rgb: [u8; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    let p = img.get_pixel_mut(x, y);
    let inv = 1.0 - a;
    p.0[0] = (p.0[0] as f32 * inv + rgb[0] as f32 * a).round() as u8;
    p.0[1] = (p.0[1] as f32 * inv + rgb[1] as f32 * a).round() as u8;
    p.0[2] = (p.0[2] as f32 * inv + rgb[2] as f32 * a).round() as u8;
    p.0[3] = p.0[3].max((a * 255.0).round() as u8);
}

fn draw_aa_disc(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, rgb: [u8; 3], alpha: f32) {
    draw_aa_capsule(img, [cx, cy], [cx, cy], radius, rgb, alpha);
}

fn draw_aa_capsule(
    img: &mut RgbaImage,
    a: [f32; 2],
    b: [f32; 2],
    radius: f32,
    rgb: [u8; 3],
    alpha: f32,
) {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || alpha <= 0.0 {
        return;
    }
    let pad = radius + 1.5;
    let x0 = (a[0].min(b[0]) - pad).floor().max(0.0) as u32;
    let y0 = (a[1].min(b[1]) - pad).floor().max(0.0) as u32;
    let x1 = (a[0].max(b[0]) + pad).ceil().min((w - 1) as f32) as u32;
    let y1 = (a[1].max(b[1]) + pad).ceil().min((h - 1) as f32) as u32;
    if x0 > x1 || y0 > y1 {
        return;
    }
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    let outer = radius + 0.75;
    let outer2 = outer * outer;
    let inner = (radius - 0.75).max(0.0);
    let inner2 = inner * inner;

    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d2 = if len2 <= 1e-6 {
                let dx = px - a[0];
                let dy = py - a[1];
                dx * dx + dy * dy
            } else {
                let t = (((px - a[0]) * abx + (py - a[1]) * aby) / len2).clamp(0.0, 1.0);
                let cx = a[0] + abx * t;
                let cy = a[1] + aby * t;
                let dx = px - cx;
                let dy = py - cy;
                dx * dx + dy * dy
            };
            if d2 >= outer2 {
                continue;
            }
            let cov = if d2 <= inner2 {
                1.0
            } else {
                ((outer - d2.sqrt()) / 1.5).clamp(0.0, 1.0)
            };
            blend_pixel(img, x, y, rgb, cov * alpha);
        }
    }
}

/// Draw crisp vector sans-serif digits (1..999) centered inside a Pin badge.
fn draw_pin_number(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, num: usize, rgb: [u8; 3]) {
    let text = num.to_string();
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len() as f32;
    let (gh, gw, gap, stroke) = match chars.len() {
        1 => (
            radius * 1.06,
            radius * 0.58,
            0.0,
            (radius * 0.145).max(1.25),
        ),
        2 => (
            radius * 0.92,
            radius * 0.48,
            radius * 0.18,
            (radius * 0.125).max(1.1),
        ),
        _ => (
            radius * 0.72,
            radius * 0.36,
            radius * 0.11,
            (radius * 0.105).max(1.0),
        ),
    };
    let total_w = n * gw + (n - 1.0) * gap;
    let start_x = cx - total_w * 0.5;
    let top_y = cy - gh * 0.5;
    for (idx, ch) in chars.into_iter().enumerate() {
        let gx = start_x + idx as f32 * (gw + gap);
        draw_vector_digit(img, gx, top_y, gw, gh, stroke, ch, rgb);
    }
}

/// Clean geometric polyline definitions for digits 0-9 in [0..1] x [0..1] glyph box.
fn digit_strokes(ch: char) -> &'static [&'static [[f32; 2]]] {
    match ch {
        '0' => &[&[
            [0.5, 0.0],
            [0.86, 0.1],
            [1.0, 0.3],
            [1.0, 0.7],
            [0.86, 0.9],
            [0.5, 1.0],
            [0.14, 0.9],
            [0.0, 0.7],
            [0.0, 0.3],
            [0.14, 0.1],
            [0.5, 0.0],
        ]],
        '1' => &[
            &[[0.22, 0.2], [0.55, 0.0], [0.55, 1.0]],
            &[[0.18, 1.0], [0.9, 1.0]],
        ],
        '2' => &[&[
            [0.06, 0.24],
            [0.24, 0.04],
            [0.58, 0.0],
            [0.88, 0.1],
            [0.98, 0.28],
            [0.86, 0.5],
            [0.04, 1.0],
            [0.98, 1.0],
        ]],
        '3' => &[
            &[
                [0.08, 0.14],
                [0.34, 0.0],
                [0.74, 0.02],
                [0.96, 0.2],
                [0.88, 0.4],
                [0.44, 0.48],
            ],
            &[
                [0.44, 0.48],
                [0.9, 0.56],
                [0.98, 0.78],
                [0.76, 0.98],
                [0.32, 1.0],
                [0.06, 0.86],
            ],
        ],
        '4' => &[&[[0.74, 1.0], [0.74, 0.0], [0.02, 0.68], [0.98, 0.68]]],
        '5' => &[&[
            [0.92, 0.0],
            [0.14, 0.0],
            [0.08, 0.46],
            [0.56, 0.38],
            [0.92, 0.52],
            [0.98, 0.74],
            [0.8, 0.96],
            [0.42, 1.0],
            [0.06, 0.86],
        ]],
        '6' => &[&[
            [0.88, 0.12],
            [0.56, 0.0],
            [0.2, 0.14],
            [0.02, 0.46],
            [0.04, 0.8],
            [0.3, 1.0],
            [0.72, 1.0],
            [0.98, 0.82],
            [0.96, 0.56],
            [0.68, 0.42],
            [0.28, 0.44],
            [0.04, 0.62],
        ]],
        '7' => &[&[[0.04, 0.0], [0.98, 0.0], [0.34, 1.0]]],
        '8' => &[
            &[
                [0.5, 0.46],
                [0.16, 0.38],
                [0.06, 0.2],
                [0.24, 0.02],
                [0.5, 0.0],
                [0.76, 0.02],
                [0.94, 0.2],
                [0.84, 0.38],
                [0.5, 0.46],
            ],
            &[
                [0.5, 0.46],
                [0.12, 0.56],
                [0.0, 0.78],
                [0.22, 0.98],
                [0.5, 1.0],
                [0.78, 0.98],
                [1.0, 0.78],
                [0.88, 0.56],
                [0.5, 0.46],
            ],
        ],
        '9' => &[&[
            [0.12, 0.88],
            [0.44, 1.0],
            [0.8, 0.86],
            [0.98, 0.54],
            [0.96, 0.2],
            [0.7, 0.0],
            [0.28, 0.0],
            [0.02, 0.18],
            [0.04, 0.44],
            [0.32, 0.58],
            [0.72, 0.56],
            [0.96, 0.38],
        ]],
        _ => &[],
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vector_digit(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    stroke: f32,
    ch: char,
    rgb: [u8; 3],
) {
    for poly in digit_strokes(ch) {
        for seg in poly.windows(2) {
            let a = [x + seg[0][0] * w, y + seg[0][1] * h];
            let b = [x + seg[1][0] * w, y + seg[1][1] * h];
            draw_aa_capsule(img, a, b, stroke, rgb, 1.0);
        }
    }
}
