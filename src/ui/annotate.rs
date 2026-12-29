use super::*;
use crate::annotate::{
    color_name, default_color, default_size, hit_test_mark, is_light_rgb, kind_ordinal,
    mark_bounds, mark_summary, pin_number, prompt_tag, render_smear_overlay, translate_mark,
    MarkItem, MarkKind, MAX_MARKS_PER_IMAGE, MAX_POINTS_PER_STROKE, PALETTE,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const UNDO_LIMIT: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnnotateTool {
    Select,
    Smear,
    Brush,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReturnView {
    None,
    Inspector(usize),
    Lightbox(usize, Option<String>),
}

struct ImageDraft {
    asset_id: String,
    file_name: String,
    marks: Vec<MarkItem>,
    original: Vec<MarkItem>,
    undo: Vec<Vec<MarkItem>>,
    redo: Vec<Vec<MarkItem>>,
}

struct DragMark {
    index: usize,
    snapshot: Vec<MarkItem>,
    last_norm: [f32; 2],
    moved: bool,
}

pub(crate) struct AnnotatorState {
    pub(crate) task_id: String,
    pub(crate) active_image: usize,
    pub(crate) return_view: ReturnView,
    images: Vec<ImageDraft>,
    prompt: String,
    original_prompt: String,
    tool: AnnotateTool,
    pin_size: f32,
    smear_size: f32,
    brush_size: f32,
    pin_color: [u8; 3],
    smear_color: [u8; 3],
    brush_color: [u8; 3],
    selected: Option<usize>,
    active_stroke: Option<MarkItem>,
    drag_mark: Option<DragMark>,
    pending_pin_click: Option<[f32; 2]>,
    hide_marks: bool,
    zoom: f32,
    pan: Vec2,
    smear_cache: Option<(u64, TextureHandle)>,
    notice: String,
}

impl AnnotatorState {
    pub(crate) fn open(task: &TaskItem, image_index: usize, return_view: ReturnView) -> Self {
        let mut images = Vec::with_capacity(1 + task.extra_refs.len());
        images.push(ImageDraft {
            asset_id: task.src_asset_id.clone(),
            file_name: task.file_name.clone(),
            marks: task.marks.clone(),
            original: task.marks.clone(),
            undo: Vec::new(),
            redo: Vec::new(),
        });
        for r in &task.extra_refs {
            images.push(ImageDraft {
                asset_id: r.asset_id.clone(),
                file_name: r.file_name.clone(),
                marks: r.marks.clone(),
                original: r.marks.clone(),
                undo: Vec::new(),
                redo: Vec::new(),
            });
        }
        let active_image = image_index.min(images.len().saturating_sub(1));
        Self {
            task_id: task.id.clone(),
            active_image,
            return_view,
            images,
            prompt: task.prompt.clone(),
            original_prompt: task.prompt.clone(),
            tool: AnnotateTool::Select,
            pin_size: default_size(MarkKind::Pin),
            smear_size: default_size(MarkKind::Smear),
            brush_size: default_size(MarkKind::Brush),
            pin_color: [255, 77, 79],
            smear_color: [99, 102, 241],
            brush_color: [255, 77, 79],
            selected: None,
            active_stroke: None,
            drag_mark: None,
            pending_pin_click: None,
            hide_marks: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            smear_cache: None,
            notice: String::new(),
        }
    }

    fn current(&self) -> &ImageDraft {
        &self.images[self.active_image]
    }

    fn current_mut(&mut self) -> &mut ImageDraft {
        &mut self.images[self.active_image]
    }

    fn has_changes(&self) -> bool {
        self.prompt != self.original_prompt
            || self.images.iter().any(|img| img.marks != img.original)
    }

    fn push_undo(&mut self, snapshot: Vec<MarkItem>) {
        let img = self.current_mut();
        if img.undo.len() >= UNDO_LIMIT {
            img.undo.remove(0);
        }
        img.undo.push(snapshot);
        img.redo.clear();
    }

    fn undo(&mut self) {
        let img = self.current_mut();
        if let Some(prev) = img.undo.pop() {
            let cur = std::mem::replace(&mut img.marks, prev);
            img.redo.push(cur);
            self.selected = None;
            self.notice = "已撤销上一步".into();
        }
    }

    fn redo(&mut self) {
        let img = self.current_mut();
        if let Some(next) = img.redo.pop() {
            let cur = std::mem::replace(&mut img.marks, next);
            img.undo.push(cur);
            self.selected = None;
            self.notice = "已重做".into();
        }
    }

    fn clear_current(&mut self) {
        if self.current().marks.is_empty() {
            return;
        }
        let snapshot = self.current().marks.clone();
        self.push_undo(snapshot);
        self.current_mut().marks.clear();
        self.selected = None;
        self.notice = "已清空当前图片标注（Ctrl+Z 可撤销）".into();
    }

    fn delete_mark(&mut self, idx: usize) {
        if idx >= self.current().marks.len() {
            return;
        }
        let snapshot = self.current().marks.clone();
        self.push_undo(snapshot);
        self.current_mut().marks.remove(idx);
        if let Some(sel) = self.selected {
            if sel == idx {
                self.selected = None;
            } else if sel > idx {
                self.selected = Some(sel - 1);
            }
        }
        self.notice = "已删除标记（Ctrl+Z 可撤销）".into();
    }

    fn switch_image(&mut self, idx: usize) {
        if idx < self.images.len() && idx != self.active_image {
            self.active_image = idx;
            self.selected = None;
            self.active_stroke = None;
            self.drag_mark = None;
            self.pending_pin_click = None;
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
            self.smear_cache = None;
        }
    }

    fn current_color(&self) -> [u8; 3] {
        if self.tool == AnnotateTool::Select {
            if let Some(m) = self.selected.and_then(|i| self.current().marks.get(i)) {
                return [m.color[0], m.color[1], m.color[2]];
            }
        }
        match self.tool {
            AnnotateTool::Select => self.pin_color,
            AnnotateTool::Smear => self.smear_color,
            AnnotateTool::Brush => self.brush_color,
        }
    }

    fn set_current_color(&mut self, rgb: [u8; 3]) {
        if self.tool == AnnotateTool::Select {
            if let Some(idx) = self.selected {
                if let Some(existing) = self.current().marks.get(idx) {
                    if [existing.color[0], existing.color[1], existing.color[2]] != rgb {
                        let snap = self.current().marks.clone();
                        self.push_undo(snap);
                        if let Some(m) = self.current_mut().marks.get_mut(idx) {
                            m.color[0] = rgb[0];
                            m.color[1] = rgb[1];
                            m.color[2] = rgb[2];
                        }
                    }
                    return;
                }
            }
            self.pin_color = rgb;
            return;
        }
        match self.tool {
            AnnotateTool::Select => self.pin_color = rgb,
            AnnotateTool::Smear => self.smear_color = rgb,
            AnnotateTool::Brush => self.brush_color = rgb,
        }
    }

    fn current_size_mut(&mut self) -> (&mut f32, std::ops::RangeInclusive<f32>, &'static str) {
        match self.tool {
            AnnotateTool::Select => (&mut self.pin_size, 0.012..=0.050, "标点大小"),
            AnnotateTool::Smear => (&mut self.smear_size, 0.018..=0.180, "涂抹粗细"),
            AnnotateTool::Brush => (&mut self.brush_size, 0.003..=0.040, "画笔粗细"),
        }
    }

    fn adjust_size(&mut self, delta: f32) {
        let (val, range, _) = self.current_size_mut();
        *val = (*val + delta).clamp(*range.start(), *range.end());
    }

    fn insert_prompt_tag(&mut self, idx: usize) {
        let multi = self.images.len() > 1;
        let tag = prompt_tag(&self.current().marks, idx, self.active_image, multi);
        if tag.is_empty() {
            return;
        }
        if !self.prompt.is_empty()
            && !self.prompt.ends_with(|c: char| {
                c.is_whitespace() || matches!(c, '，' | '。' | '、' | ',' | '：' | ':' | '；')
            })
        {
            self.prompt.push(' ');
        }
        self.prompt.push_str(&tag);
        self.notice = format!("已插入「{tag}」到提示词");
    }

    fn ensure_smear_texture(&mut self, ctx: &Context, aspect: f32) -> Option<TextureHandle> {
        let cur_marks = &self.images[self.active_image].marks;
        let active_smear = self
            .active_stroke
            .as_ref()
            .filter(|m| m.kind == MarkKind::Smear);
        let has_smear =
            active_smear.is_some() || cur_marks.iter().any(|m| m.kind == MarkKind::Smear);
        if !has_smear {
            self.smear_cache = None;
            return None;
        }
        let mut hasher = DefaultHasher::new();
        self.active_image.hash(&mut hasher);
        (aspect.clamp(0.05, 20.0) * 100.0)
            .round()
            .to_bits()
            .hash(&mut hasher);
        for m in cur_marks.iter().chain(active_smear) {
            if m.kind != MarkKind::Smear {
                continue;
            }
            m.color.hash(&mut hasher);
            m.size.to_bits().hash(&mut hasher);
            m.points.len().hash(&mut hasher);
            for p in &m.points {
                p[0].to_bits().hash(&mut hasher);
                p[1].to_bits().hash(&mut hasher);
            }
        }
        let sig = hasher.finish();
        if let Some((old_sig, tex)) = &self.smear_cache {
            if *old_sig == sig {
                return Some(tex.clone());
            }
        }
        let max_side = 640.0_f32;
        let aspect = aspect.clamp(0.0625, 16.0);
        let (w, h) = if aspect >= 1.0 {
            (
                max_side as u32,
                (max_side / aspect).round().max(16.0) as u32,
            )
        } else {
            (
                (max_side * aspect).round().max(16.0) as u32,
                max_side as u32,
            )
        };
        let mut combined: Vec<MarkItem> = cur_marks
            .iter()
            .filter(|m| m.kind == MarkKind::Smear)
            .cloned()
            .collect();
        if let Some(s) = active_smear {
            combined.push(s.clone());
        }
        let raw = render_smear_overlay(w, h, &combined);
        let color_img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &raw);
        let tex = ctx.load_texture("annotate-smear-layer", color_img, TextureOptions::LINEAR);
        self.smear_cache = Some((sig, tex.clone()));
        Some(tex)
    }

    fn commit_to_task(&self, task: &mut TaskItem) -> bool {
        let mut changed = false;
        if let Some(first) = self.images.first() {
            if task.marks != first.marks {
                task.marks = first.marks.clone();
                changed = true;
            }
        }
        for (draft, extra) in self.images.iter().skip(1).zip(task.extra_refs.iter_mut()) {
            if extra.marks != draft.marks {
                extra.marks = draft.marks.clone();
                changed = true;
            }
        }
        if task.prompt != self.prompt {
            task.prompt = self.prompt.clone();
            if !task.prompt.trim().is_empty() {
                task.checked = true;
            }
            changed = true;
        }
        changed
    }
}

// ---------- Reusable Mark Overlay Renderer ----------

/// Draw marks directly over an image's rendered `img_rect` clipped to `clip`.
/// When `smear_tex` is provided (inside the editor), smear marks use the flat-alpha texture
/// for silky-smooth uniform translucency.
pub(crate) fn paint_marks_overlay(
    ui: &Ui,
    img_rect: Rect,
    clip: Rect,
    marks: &[MarkItem],
    extra_stroke: Option<&MarkItem>,
    selected: Option<usize>,
    smear_tex: Option<&TextureHandle>,
    compact: bool,
) {
    if marks.is_empty() && extra_stroke.is_none() {
        return;
    }
    let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
    let short = img_rect.width().min(img_rect.height()).max(1.0);
    let to_pos = |p: [f32; 2]| {
        pos2(
            img_rect.left() + p[0] * img_rect.width(),
            img_rect.top() + p[1] * img_rect.height(),
        )
    };

    // 1. Smear layer
    if let Some(tex) = smear_tex {
        painter.image(
            tex.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        for m in marks.iter().chain(extra_stroke) {
            if m.kind != MarkKind::Smear || m.points.is_empty() {
                continue;
            }
            let width = (m.size * short).max(if compact { 2.5 } else { 4.0 });
            let alpha = ((m.color[3] as f32) * 0.65).clamp(48.0, 125.0) as u8;
            let color = Color32::from_rgba_unmultiplied(m.color[0], m.color[1], m.color[2], alpha);
            paint_stroke(&painter, &m.points, to_pos, width, color);
        }
    }

    // 2. Brush layer
    for m in marks.iter().chain(extra_stroke) {
        if m.kind != MarkKind::Brush || m.points.is_empty() {
            continue;
        }
        let width = (m.size * short).max(if compact { 1.4 } else { 2.0 });
        let color = Color32::from_rgba_unmultiplied(m.color[0], m.color[1], m.color[2], m.color[3]);
        paint_stroke(&painter, &m.points, to_pos, width, color);
    }

    // 3. Pin layer
    let mut pin_num = 0usize;
    for (idx, m) in marks.iter().enumerate() {
        if m.kind != MarkKind::Pin {
            continue;
        }
        pin_num += 1;
        let Some(&pt) = m.points.first() else {
            continue;
        };
        let center = to_pos(pt);
        let radius = if compact {
            (m.size * short).clamp(5.5, 13.0)
        } else {
            (m.size * short).clamp(10.0, 44.0)
        };
        let rgb = [m.color[0], m.color[1], m.color[2]];
        let fill = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        let light = is_light_rgb(rgb);
        let border_col = if light {
            Color32::from_rgb(28, 32, 44)
        } else {
            Color32::WHITE
        };
        let text_col = if light {
            Color32::from_rgb(24, 24, 27)
        } else {
            Color32::WHITE
        };
        let ring = (radius * 0.16).clamp(1.2, 3.2);

        if selected == Some(idx) {
            painter.circle_stroke(
                center,
                radius + ring + 4.5,
                Stroke::new(2.2_f32, Color32::from_rgb(96, 165, 250)),
            );
            painter.circle_stroke(
                center,
                radius + ring + 2.2,
                Stroke::new(1.5_f32, Color32::WHITE),
            );
        }
        painter.circle_filled(
            center + vec2(0.0, radius * 0.14),
            radius + ring,
            Color32::from_black_alpha(72),
        );
        painter.circle_filled(center, radius + ring, border_col);
        painter.circle_filled(center, radius, fill);

        let font_size = if pin_num >= 10 {
            radius * 1.08
        } else {
            radius * 1.28
        };
        if radius >= 6.5 {
            painter.text(
                center,
                Align2::CENTER_CENTER,
                pin_num.to_string(),
                FontId::proportional(font_size),
                text_col,
            );
        }
    }

    // 4. Selection bounding box for Smear / Brush
    if let Some(idx) = selected {
        if let Some(m) = marks.get(idx).filter(|m| m.kind != MarkKind::Pin) {
            if let Some((min_p, max_p)) = mark_bounds(m) {
                let pad = (m.size * short * 0.52 + 5.0).max(8.0);
                let bbox = Rect::from_min_max(to_pos(min_p), to_pos(max_p)).expand(pad);
                painter.rect_stroke(
                    bbox,
                    6.0,
                    Stroke::new(2.0_f32, Color32::WHITE),
                    StrokeKind::Outside,
                );
                painter.rect_stroke(bbox, 6.0, Stroke::new(1.4_f32, BLUE), StrokeKind::Inside);
                for corner in [
                    bbox.left_top(),
                    bbox.right_top(),
                    bbox.left_bottom(),
                    bbox.right_bottom(),
                ] {
                    painter.circle_filled(corner, 3.5, Color32::WHITE);
                    painter.circle_stroke(corner, 3.5, Stroke::new(1.3_f32, BLUE));
                }
            }
        }
    }
}

fn paint_stroke(
    painter: &Painter,
    points: &[[f32; 2]],
    to_pos: impl Fn([f32; 2]) -> Pos2,
    width: f32,
    color: Color32,
) {
    let r = width * 0.5;
    if points.len() == 1 {
        painter.circle_filled(to_pos(points[0]), r, color);
        return;
    }
    let screen_pts: Vec<Pos2> = points.iter().copied().map(to_pos).collect();
    painter.add(Shape::line(screen_pts.clone(), Stroke::new(width, color)));
    if let (Some(&first), Some(&last)) = (screen_pts.first(), screen_pts.last()) {
        painter.circle_filled(first, r, color);
        painter.circle_filled(last, r, color);
    }
}

/// Small pill badge shown on image thumbnails when marks exist.
pub(crate) fn mark_count_badge(ui: &Ui, rect: Rect, count: usize) {
    if count == 0 {
        return;
    }
    let label = format!("标 {count}");
    let w = if count >= 10 { 46.0 } else { 40.0 };
    let badge = Rect::from_min_size(rect.right_bottom() - vec2(w + 6.0, 25.0), vec2(w, 20.0));
    let p = ui.painter();
    p.rect_filled(
        badge,
        6.0,
        Color32::from_rgba_unmultiplied(235, 68, 72, 220),
    );
    p.text(
        badge.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        Color32::WHITE,
    );
}

// ---------- Vector Tool Icons (Doubao Capsule Toolbar) ----------

fn paint_tool_icon(painter: &Painter, center: Pos2, tool: AnnotateTool, color: Color32) {
    let s = Stroke::new(1.75_f32, color);
    match tool {
        AnnotateTool::Select => {
            // Pointer arrow + small pin circle
            let poly = vec![
                center + vec2(-6.5, -7.0),
                center + vec2(-6.5, 5.5),
                center + vec2(-2.2, 2.2),
                center + vec2(0.8, 7.2),
                center + vec2(3.0, 6.0),
                center + vec2(0.0, 1.0),
                center + vec2(4.6, 0.4),
            ];
            painter.add(Shape::convex_polygon(poly, color, Stroke::NONE));
            painter.circle_stroke(center + vec2(5.2, -5.0), 2.8, Stroke::new(1.5_f32, color));
        }
        AnnotateTool::Smear => {
            // Soft translucent smear swath + tilted applicator
            painter.line_segment(
                [center + vec2(-7.0, 5.5), center + vec2(4.5, 5.5)],
                Stroke::new(4.2_f32, color.gamma_multiply(0.42)),
            );
            painter.line_segment(
                [center + vec2(-3.5, 3.5), center + vec2(5.5, -5.5)],
                Stroke::new(4.2_f32, color),
            );
            painter.circle_filled(center + vec2(-5.2, 5.2), 2.3, color);
        }
        AnnotateTool::Brush => {
            // Crisp pen / brush nib + curved stroke
            painter.line_segment([center + vec2(-6.0, 6.0), center + vec2(5.5, -5.5)], s);
            painter.line_segment(
                [center + vec2(2.8, -6.5), center + vec2(6.5, -2.8)],
                Stroke::new(1.5_f32, color),
            );
            painter.circle_filled(center + vec2(-6.2, 6.2), 1.8, color);
            painter.line_segment(
                [center + vec2(-2.5, 6.8), center + vec2(6.0, 6.8)],
                Stroke::new(1.5_f32, color.gamma_multiply(0.75)),
            );
        }
    }
}

fn tool_pill_button(
    ui: &mut Ui,
    tool: AnnotateTool,
    label: &str,
    hint: &str,
    active: bool,
    dark: bool,
) -> Response {
    let desired = vec2(74.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();
    let fill = if active {
        BLUE
    } else if hovered {
        if dark {
            Color32::from_rgb(56, 62, 82)
        } else {
            Color32::from_rgb(232, 236, 248)
        }
    } else {
        Color32::TRANSPARENT
    };
    let fg = if active {
        Color32::WHITE
    } else if dark {
        Color32::from_rgb(228, 234, 248)
    } else {
        Color32::from_rgb(35, 42, 64)
    };
    let p = ui.painter();
    p.rect_filled(rect, 9.0, fill);
    paint_tool_icon(p, pos2(rect.left() + 18.0, rect.center().y), tool, fg);
    p.text(
        pos2(rect.left() + 33.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        fg,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

// ---------- App Integration: Modal Annotation Editor ----------

impl App {
    pub(crate) fn open_annotator(
        &mut self,
        task_idx: usize,
        image_index: usize,
        return_view: ReturnView,
    ) {
        let Some(t) = self.st.tasks.get(task_idx) else {
            return;
        };
        if !idle(t) {
            self.status = "任务排队或生成中，暂不可编辑标点".into();
            return;
        }
        self.preview = None;
        self.annotator = Some(AnnotatorState::open(t, image_index, return_view));
    }

    pub(crate) fn annotator_modal(&mut self, ctx: &Context) {
        let Some(mut ed) = self.annotator.take() else {
            return;
        };
        let dark = self.cfg.dark;
        let (bg, paper, border, muted, ink) = palette(dark);
        let mut action: Option<bool> = None; // Some(true) = commit, Some(false) = cancel

        // Keyboard shortcuts when no TextEdit has focus
        let typing = ctx.wants_keyboard_input();
        if !typing && self.confirm_dialog.is_none() {
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::CTRL, Key::Z) {
                    if i.modifiers.shift {
                        ed.redo();
                    } else {
                        ed.undo();
                    }
                } else if i.consume_key(Modifiers::CTRL, Key::Y) {
                    ed.redo();
                } else if i.consume_key(Modifiers::NONE, Key::Num1) {
                    ed.tool = AnnotateTool::Select;
                } else if i.consume_key(Modifiers::NONE, Key::Num2) {
                    ed.tool = AnnotateTool::Smear;
                } else if i.consume_key(Modifiers::NONE, Key::Num3) {
                    ed.tool = AnnotateTool::Brush;
                } else if i.consume_key(Modifiers::NONE, Key::H) {
                    ed.hide_marks = !ed.hide_marks;
                } else if i.consume_key(Modifiers::NONE, Key::OpenBracket) {
                    let step = match ed.tool {
                        AnnotateTool::Select => -0.003,
                        AnnotateTool::Smear => -0.010,
                        AnnotateTool::Brush => -0.002,
                    };
                    ed.adjust_size(step);
                } else if i.consume_key(Modifiers::NONE, Key::CloseBracket) {
                    let step = match ed.tool {
                        AnnotateTool::Select => 0.003,
                        AnnotateTool::Smear => 0.010,
                        AnnotateTool::Brush => 0.002,
                    };
                    ed.adjust_size(step);
                } else if i.consume_key(Modifiers::NONE, Key::Delete)
                    || i.consume_key(Modifiers::NONE, Key::Backspace)
                {
                    if let Some(sel) = ed.selected {
                        ed.delete_mark(sel);
                    }
                } else if i.consume_key(Modifiers::NONE, Key::Escape) {
                    if ed.selected.is_some() {
                        ed.selected = None;
                    } else if !ed.has_changes() {
                        action = Some(false);
                    }
                }
            });
        }

        let screen = ctx.screen_rect().size();
        let modal_w = (screen.x - 48.0).clamp(860.0, 1680.0);
        let modal_h = (screen.y - 56.0).clamp(580.0, 1080.0);
        let inner_w = modal_w - 32.0;
        let inner_h = modal_h - 32.0;
        let id = Id::new("image-annotator");

        Modal::new(id)
            .area(Modal::default_area(id).order(Order::Middle))
            .backdrop_color(Color32::from_black_alpha(if dark { 165 } else { 115 }))
            .frame(
                Frame::window(&ctx.style())
                    .fill(paper)
                    .stroke(Stroke::new(1.0_f32, border))
                    .inner_margin(16)
                    .corner_radius(16),
            )
            .show(ctx, |ui| {
                ui.set_width(inner_w);
                ui.set_height(inner_h);

                // ---- Top Header Bar ----
                ui.horizontal(|ui| {
                    ui.label(RichText::new("图片标点").size(18.0).strong().color(ink));
                    ui.add_space(4.0);
                    let (pins, smears, brushes) = mark_summary(&ed.current().marks);
                    dim(
                        ui,
                        format!("标点 {pins} · 涂抹 {smears} · 画笔 {brushes}"),
                    );

                    // Image switcher pills if multi-image task
                    if ed.images.len() > 1 {
                        ui.separator();
                        for idx in 0..ed.images.len() {
                            let cnt = ed.images[idx].marks.len();
                            let base = if idx == 0 {
                                "图1 主".to_string()
                            } else {
                                format!("图{}", idx + 1)
                            };
                            let text = if cnt > 0 {
                                format!("{base} ({cnt})")
                            } else {
                                base
                            };
                            let selected = idx == ed.active_image;
                            if ui
                                .add(Button::new(text).selected(selected).small())
                                .clicked()
                            {
                                ed.switch_image(idx);
                            }
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_btn(ui, "完成", 74.0, 31.0) {
                            action = Some(true);
                        }
                        if ui
                            .add_sized([68.0, 31.0], Button::new("取消").corner_radius(8))
                            .clicked()
                        {
                            action = Some(false);
                        }
                        ui.separator();
                        if ui
                            .add(Button::new("复位").small())
                            .on_hover_text("恢复 100% 视图")
                            .clicked()
                        {
                            ed.zoom = 1.0;
                            ed.pan = Vec2::ZERO;
                        }
                        if ui.add(Button::new("+").small()).clicked() {
                            ed.zoom = (ed.zoom * 1.25).clamp(1.0, 6.0);
                        }
                        ui.label(
                            RichText::new(format!("{}%", (ed.zoom * 100.0).round() as i32))
                                .size(12.5)
                                .color(muted),
                        );
                        if ui.add(Button::new("-").small()).clicked() {
                            ed.zoom = (ed.zoom / 1.25).clamp(1.0, 6.0);
                            if ed.zoom <= 1.01 {
                                ed.pan = Vec2::ZERO;
                            }
                        }
                        ui.separator();
                        if ui
                            .add(Button::new("对比原图").selected(ed.hide_marks).small())
                            .on_hover_text("快捷键 H · 临时隐藏标注查看原图")
                            .clicked()
                        {
                            ed.hide_marks = !ed.hide_marks;
                        }
                    });
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                // ---- Main 2-Column Body ----
                let side_w = 280.0_f32;
                let body_h = (inner_h - 52.0).max(320.0);
                let canvas_w = (inner_w - side_w - 14.0).max(460.0);

                ui.horizontal_top(|ui| {
                    // ===== Left: Interactive Canvas + Bottom Doubao Capsule Toolbar =====
                    ui.vertical(|ui| {
                        ui.set_width(canvas_w);
                        ui.set_height(body_h);

                        let toolbar_h = 54.0;
                        let canvas_h = (body_h - toolbar_h - 10.0).max(240.0);
                        let (canvas_rect, resp) =
                            ui.allocate_exact_size(vec2(canvas_w, canvas_h), Sense::click_and_drag());

                        let canvas_bg = if dark {
                            Color32::from_rgb(16, 19, 27)
                        } else {
                            Color32::from_rgb(233, 237, 245)
                        };
                        ui.painter().rect_filled(canvas_rect, 12.0, canvas_bg);
                        ui.painter().rect_stroke(
                            canvas_rect,
                            12.0,
                            Stroke::new(1.0_f32, border),
                            StrokeKind::Inside,
                        );

                        // Zoom via mouse wheel over canvas
                        if resp.hovered() {
                            let wheel_y = ctx.input(|i| i.smooth_scroll_delta.y);
                            if wheel_y.abs() > 0.01 {
                                let old_zoom = ed.zoom;
                                let factor = (1.0 + wheel_y * 0.0045).clamp(0.75, 1.35);
                                ed.zoom = (ed.zoom * factor).clamp(1.0, 6.0);
                                if let Some(ptr) = ctx.input(|i| i.pointer.hover_pos()) {
                                    let rel = ptr - canvas_rect.center() - ed.pan;
                                    ed.pan -= rel * (ed.zoom / old_zoom - 1.0);
                                }
                            }
                        }

                        // Pan via middle/right drag or Space + left drag
                        let space_down = !typing && ctx.input(|i| i.key_down(Key::Space));
                        let panning = resp.dragged_by(PointerButton::Middle)
                            || resp.dragged_by(PointerButton::Secondary)
                            || (space_down && resp.dragged_by(PointerButton::Primary));
                        if panning {
                            ed.pan += resp.drag_delta();
                        }
                        let cap = canvas_rect.size() * (ed.zoom - 1.0) * 0.52;
                        ed.pan = ed.pan.clamp(-cap, cap);
                        if ed.zoom <= 1.01 {
                            ed.pan = Vec2::ZERO;
                        }

                        let view_rect = Rect::from_center_size(
                            canvas_rect.center() + ed.pan,
                            canvas_rect.size().max(vec2(1.0, 1.0)) * ed.zoom * 0.96,
                        );
                        let asset_id = ed.current().asset_id.clone();
                        let drawn_rect =
                            self.cache.paint(ui, &asset_id, view_rect, canvas_rect, true);

                        // Canvas pointer editing logic
                        if let Some(img_rect) = drawn_rect {
                            let aspect = (img_rect.width() / img_rect.height().max(1.0)).max(0.01);
                            let to_norm = |p: Pos2| -> [f32; 2] {
                                [
                                    ((p.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0),
                                    ((p.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0),
                                ]
                            };
                            let in_img = |p: Pos2| img_rect.contains(p) && canvas_rect.contains(p);

                            let (primary_pressed, primary_down, primary_released, secondary_clicked, ptr_pos) =
                                ctx.input(|i| {
                                    (
                                        i.pointer.primary_pressed(),
                                        i.pointer.primary_down(),
                                        i.pointer.primary_released(),
                                        i.pointer.secondary_clicked(),
                                        i.pointer.interact_pos(),
                                    )
                                });

                            if !space_down && !ed.hide_marks {
                                match ed.tool {
                                    AnnotateTool::Select => {
                                        if secondary_clicked {
                                            if let Some(pos) = ptr_pos.filter(|p| in_img(*p)) {
                                                let norm = to_norm(pos);
                                                if let Some(hit) =
                                                    hit_test_mark(&ed.current().marks, norm, aspect)
                                                {
                                                    ed.delete_mark(hit);
                                                }
                                            }
                                        }
                                        if primary_pressed
                                            && (resp.hovered() || resp.is_pointer_button_down_on())
                                        {
                                            if let Some(pos) = ptr_pos.filter(|p| in_img(*p)) {
                                                let norm = to_norm(pos);
                                                if let Some(hit) =
                                                    hit_test_mark(&ed.current().marks, norm, aspect)
                                                {
                                                    ed.selected = Some(hit);
                                                    ed.drag_mark = Some(DragMark {
                                                        index: hit,
                                                        snapshot: ed.current().marks.clone(),
                                                        last_norm: norm,
                                                        moved: false,
                                                    });
                                                    ed.pending_pin_click = None;
                                                } else {
                                                    ed.selected = None;
                                                    ed.pending_pin_click = Some(norm);
                                                }
                                            }
                                        }
                                        if primary_down {
                                            if let (Some(drag), Some(pos)) =
                                                (&mut ed.drag_mark, ptr_pos)
                                            {
                                                let norm = to_norm(pos);
                                                let dx = norm[0] - drag.last_norm[0];
                                                let dy = norm[1] - drag.last_norm[1];
                                                if dx.abs() > 1e-5 || dy.abs() > 1e-5 {
                                                    drag.moved = true;
                                                    drag.last_norm = norm;
                                                    let idx = drag.index;
                                                    if let Some(m) =
                                                        ed.images[ed.active_image].marks.get_mut(idx)
                                                    {
                                                        translate_mark(m, dx, dy);
                                                    }
                                                }
                                            }
                                        }
                                        if primary_released {
                                            if let Some(drag) = ed.drag_mark.take() {
                                                if drag.moved {
                                                    ed.push_undo(drag.snapshot);
                                                }
                                            } else if let Some(start_norm) =
                                                ed.pending_pin_click.take()
                                            {
                                                if let Some(pos) = ptr_pos.filter(|p| in_img(*p)) {
                                                    let end_norm = to_norm(pos);
                                                    let d = (end_norm[0] - start_norm[0])
                                                        .hypot(end_norm[1] - start_norm[1]);
                                                    if d < 0.025 {
                                                        if ed.current().marks.len()
                                                            >= MAX_MARKS_PER_IMAGE
                                                        {
                                                            ed.notice = format!(
                                                                "单张图片最多支持 {MAX_MARKS_PER_IMAGE} 个标记"
                                                            );
                                                        } else {
                                                            let snap = ed.current().marks.clone();
                                                            ed.push_undo(snap);
                                                            let pin = MarkItem {
                                                                id: uid(),
                                                                kind: MarkKind::Pin,
                                                                color: [
                                                                    ed.pin_color[0],
                                                                    ed.pin_color[1],
                                                                    ed.pin_color[2],
                                                                    255,
                                                                ],
                                                                size: ed.pin_size,
                                                                points: vec![end_norm],
                                                                note: String::new(),
                                                            };
                                                            ed.current_mut().marks.push(pin);
                                                            let new_idx =
                                                                ed.current().marks.len() - 1;
                                                            ed.selected = Some(new_idx);
                                                            let num = pin_number(
                                                                &ed.current().marks,
                                                                new_idx,
                                                            )
                                                            .unwrap_or(1);
                                                            ed.notice = format!("已添加标点 {num}");
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    AnnotateTool::Smear | AnnotateTool::Brush => {
                                        let kind = if ed.tool == AnnotateTool::Smear {
                                            MarkKind::Smear
                                        } else {
                                            MarkKind::Brush
                                        };
                                        if primary_pressed
                                            && (resp.hovered() || resp.is_pointer_button_down_on())
                                        {
                                            if let Some(pos) = ptr_pos.filter(|p| in_img(*p)) {
                                                if ed.current().marks.len() >= MAX_MARKS_PER_IMAGE {
                                                    ed.notice = format!(
                                                        "单张图片最多支持 {MAX_MARKS_PER_IMAGE} 个标记"
                                                    );
                                                } else {
                                                    let rgb = if kind == MarkKind::Smear {
                                                        ed.smear_color
                                                    } else {
                                                        ed.brush_color
                                                    };
                                                    let alpha = if kind == MarkKind::Smear {
                                                        default_color(MarkKind::Smear)[3]
                                                    } else {
                                                        255
                                                    };
                                                    let size = if kind == MarkKind::Smear {
                                                        ed.smear_size
                                                    } else {
                                                        ed.brush_size
                                                    };
                                                    ed.selected = None;
                                                    ed.active_stroke = Some(MarkItem {
                                                        id: uid(),
                                                        kind,
                                                        color: [rgb[0], rgb[1], rgb[2], alpha],
                                                        size,
                                                        points: vec![to_norm(pos)],
                                                        note: String::new(),
                                                    });
                                                }
                                            }
                                        }
                                        if primary_down {
                                            if let (Some(stroke), Some(pos)) =
                                                (&mut ed.active_stroke, ptr_pos)
                                            {
                                                let norm = to_norm(pos);
                                                let should_push = stroke
                                                    .points
                                                    .last()
                                                    .is_none_or(|last| {
                                                        (norm[0] - last[0])
                                                            .hypot(norm[1] - last[1])
                                                            >= 0.0022
                                                    });
                                                if should_push
                                                    && stroke.points.len() < MAX_POINTS_PER_STROKE
                                                {
                                                    stroke.points.push(norm);
                                                }
                                            }
                                        }
                                        if primary_released {
                                            if let Some(stroke) = ed.active_stroke.take() {
                                                let snap = ed.current().marks.clone();
                                                ed.push_undo(snap);
                                                ed.current_mut().marks.push(stroke);
                                            }
                                        }
                                    }
                                }
                            }

                            // Render marks overlay onto canvas
                            if !ed.hide_marks {
                                let smear_tex = ed.ensure_smear_texture(ctx, aspect);
                                paint_marks_overlay(
                                    ui,
                                    img_rect,
                                    canvas_rect,
                                    &ed.current().marks,
                                    ed.active_stroke.as_ref(),
                                    ed.selected,
                                    smear_tex.as_ref(),
                                    false,
                                );
                            }

                            // Live brush / pin cursor preview on hover
                            if resp.hovered() && !ed.hide_marks {
                                if let Some(hover) = ctx.input(|i| i.pointer.hover_pos()) {
                                    if space_down || panning {
                                        ctx.set_cursor_icon(CursorIcon::Grabbing);
                                    } else if in_img(hover) {
                                        let short = img_rect.width().min(img_rect.height());
                                        let p = ui.painter().with_clip_rect(canvas_rect);
                                        match ed.tool {
                                            AnnotateTool::Select => {
                                                let hit = hit_test_mark(
                                                    &ed.current().marks,
                                                    to_norm(hover),
                                                    aspect,
                                                );
                                                if ed.drag_mark.is_some() {
                                                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                                                } else if hit.is_some() {
                                                    ctx.set_cursor_icon(CursorIcon::Grab);
                                                } else {
                                                    ctx.set_cursor_icon(CursorIcon::Crosshair);
                                                    let r = (ed.pin_size * short).clamp(10.0, 40.0);
                                                    let next_num = ed
                                                        .current()
                                                        .marks
                                                        .iter()
                                                        .filter(|m| m.kind == MarkKind::Pin)
                                                        .count()
                                                        + 1;
                                                    let c = Color32::from_rgba_unmultiplied(
                                                        ed.pin_color[0],
                                                        ed.pin_color[1],
                                                        ed.pin_color[2],
                                                        110,
                                                    );
                                                    p.circle_filled(hover, r, c);
                                                    p.circle_stroke(
                                                        hover,
                                                        r,
                                                        Stroke::new(
                                                            1.4_f32,
                                                            Color32::from_white_alpha(190),
                                                        ),
                                                    );
                                                    p.text(
                                                        hover,
                                                        Align2::CENTER_CENTER,
                                                        next_num.to_string(),
                                                        FontId::proportional(r * 1.15),
                                                        Color32::from_white_alpha(220),
                                                    );
                                                }
                                            }
                                            AnnotateTool::Smear => {
                                                ctx.set_cursor_icon(CursorIcon::None);
                                                let r = (ed.smear_size * short * 0.5).max(3.0);
                                                let fill = Color32::from_rgba_unmultiplied(
                                                    ed.smear_color[0],
                                                    ed.smear_color[1],
                                                    ed.smear_color[2],
                                                    72,
                                                );
                                                p.circle_filled(hover, r, fill);
                                                p.circle_stroke(
                                                    hover,
                                                    r,
                                                    Stroke::new(1.5_f32, Color32::WHITE),
                                                );
                                                p.circle_stroke(
                                                    hover,
                                                    (r - 1.2).max(1.0),
                                                    Stroke::new(
                                                        1.0_f32,
                                                        Color32::from_black_alpha(160),
                                                    ),
                                                );
                                            }
                                            AnnotateTool::Brush => {
                                                ctx.set_cursor_icon(CursorIcon::None);
                                                let r = (ed.brush_size * short * 0.5).max(2.0);
                                                let fill = Color32::from_rgba_unmultiplied(
                                                    ed.brush_color[0],
                                                    ed.brush_color[1],
                                                    ed.brush_color[2],
                                                    180,
                                                );
                                                p.circle_filled(hover, r, fill);
                                                p.circle_stroke(
                                                    hover,
                                                    r + 1.0,
                                                    Stroke::new(1.2_f32, Color32::WHITE),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Subtle hint tag at top-left of canvas
                        let tip = if ed.hide_marks {
                            "正在预览原图（按 H 恢复标注）"
                        } else {
                            match ed.tool {
                                AnnotateTool::Select => {
                                    "点击图片打序号标点 · 点选已有标记可拖动 · 右键/Delete 删除 · 滚轮缩放"
                                }
                                AnnotateTool::Smear => {
                                    "按住左键涂抹需修改区域 · [ / ] 调粗细 · 按住 Space 或右键拖动画布"
                                }
                                AnnotateTool::Brush => {
                                    "按住左键自由画圈或勾勒轮廓 · [ / ] 调粗细 · 按住 Space 或右键拖动画布"
                                }
                            }
                        };
                        let tip_galley = ui.painter().layout_no_wrap(
                            tip.to_owned(),
                            FontId::proportional(12.0),
                            Color32::from_white_alpha(230),
                        );
                        let tip_rect = Rect::from_min_size(
                            canvas_rect.min + vec2(12.0, 10.0),
                            tip_galley.size() + vec2(18.0, 10.0),
                        );
                        ui.painter().rect_filled(
                            tip_rect,
                            8.0,
                            Color32::from_black_alpha(155),
                        );
                        ui.painter().galley(
                            tip_rect.min + vec2(9.0, 5.0),
                            tip_galley,
                            Color32::WHITE,
                        );

                        ui.add_space(10.0);

                        // ===== Bottom Doubao Capsule Toolbar =====
                        let bar_fill = if dark {
                            Color32::from_rgb(27, 31, 42)
                        } else {
                            bg
                        };
                        Frame::new()
                            .fill(bar_fill)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(14.0)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(canvas_w - 26.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.spacing_mut().slider_width = 76.0;
                                    if tool_pill_button(
                                        ui,
                                        AnnotateTool::Select,
                                        "选择",
                                        "快捷键 1 · 点击图片打序号标点，点选已有标记可移动/删除",
                                        ed.tool == AnnotateTool::Select,
                                        dark,
                                    )
                                    .clicked()
                                    {
                                        ed.tool = AnnotateTool::Select;
                                    }
                                    if tool_pill_button(
                                        ui,
                                        AnnotateTool::Smear,
                                        "涂抹",
                                        "快捷键 2 · 半透明高亮涂抹选区（均匀不叠色）",
                                        ed.tool == AnnotateTool::Smear,
                                        dark,
                                    )
                                    .clicked()
                                    {
                                        ed.tool = AnnotateTool::Smear;
                                        ed.selected = None;
                                    }
                                    if tool_pill_button(
                                        ui,
                                        AnnotateTool::Brush,
                                        "画笔",
                                        "快捷键 3 · 自由画笔圈选或绘制引导线",
                                        ed.tool == AnnotateTool::Brush,
                                        dark,
                                    )
                                    .clicked()
                                    {
                                        ed.tool = AnnotateTool::Brush;
                                        ed.selected = None;
                                    }

                                    ui.separator();

                                    // Size slider for active tool
                                    let (size_val, range, size_label) = ed.current_size_mut();
                                    let old_val = *size_val;
                                    ui.label(
                                        RichText::new(size_label).size(12.5).color(muted),
                                    );
                                    let slider = ui.add(
                                        Slider::new(size_val, range)
                                            .show_value(false)
                                            .custom_formatter(|v, _| {
                                                format!("{:.0}", v * 1000.0)
                                            }),
                                    );
                                    let _ = (old_val, slider);

                                    ui.separator();

                                    // Color swatches
                                    let active_rgb = ed.current_color();
                                    for &(rgb, cname) in &PALETTE {
                                        let is_cur = active_rgb == rgb;
                                        let (r, resp) = ui.allocate_exact_size(
                                            vec2(22.0, 22.0),
                                            Sense::click(),
                                        );
                                        let p = ui.painter();
                                        let c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                                        if is_cur {
                                            p.circle_stroke(
                                                r.center(),
                                                10.0,
                                                Stroke::new(2.0_f32, BLUE),
                                            );
                                        }
                                        p.circle_filled(r.center(), 7.4, c);
                                        p.circle_stroke(
                                            r.center(),
                                            7.4,
                                            Stroke::new(
                                                1.0_f32,
                                                if is_light_rgb(rgb) {
                                                    Color32::from_gray(140)
                                                } else {
                                                    Color32::from_white_alpha(90)
                                                },
                                            ),
                                        );
                                        if resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text(format!("{cname}色"))
                                            .clicked()
                                        {
                                            ed.set_current_color(rgb);
                                        }
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let can_clear = !ed.current().marks.is_empty();
                                        let can_redo = !ed.current().redo.is_empty();
                                        let can_undo = !ed.current().undo.is_empty();
                                        if ui
                                            .add_enabled(can_clear, Button::new("清空").small())
                                            .on_hover_text("清空当前图片的全部标注")
                                            .clicked()
                                        {
                                            ed.clear_current();
                                        }
                                        if ui
                                            .add_enabled(can_redo, Button::new("重做").small())
                                            .on_hover_text("Ctrl + Y")
                                            .clicked()
                                        {
                                            ed.redo();
                                        }
                                        if ui
                                            .add_enabled(can_undo, Button::new("撤销").small())
                                            .on_hover_text("Ctrl + Z")
                                            .clicked()
                                        {
                                            ed.undo();
                                        }
                                    });
                                });
                            });
                    });

                    ui.add_space(6.0);

                    // ===== Right Side Panel: Marks List & Prompt Linking =====
                    ui.vertical(|ui| {
                        ui.set_width(side_w);
                        ui.set_height(body_h);
                        Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(12.0)
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.set_width(side_w - 24.0);
                                ui.set_height(body_h - 24.0);

                            ui.horizontal(|ui| {
                                section(ui, "当前图标记");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    dim(
                                        ui,
                                        format!("{} 项", ed.current().marks.len()),
                                    );
                                });
                            });
                            dim(
                                ui,
                                trim(&ed.current().file_name, 26),
                            );
                            ui.add_space(4.0);

                            let list_h = (body_h * 0.44).clamp(150.0, 340.0);
                            let mut select_req = None;
                            let mut insert_req = None;
                            let mut delete_req = None;

                            ScrollArea::vertical()
                                .id_salt(("annotate-mark-list", ed.active_image))
                                .max_height(list_h)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    if ed.current().marks.is_empty() {
                                        ui.add_space(14.0);
                                        dim(
                                            ui,
                                            "暂无标记。\n• 用「选择」点击图片打标点 ①②③\n• 用「涂抹」涂出需要重绘的区域\n• 用「画笔」圈选或勾勒修改轮廓",
                                        );
                                    } else {
                                        let marks_ref = &ed.images[ed.active_image].marks;
                                        for (idx, m) in marks_ref.iter().enumerate() {
                                            let is_sel = ed.selected == Some(idx);
                                            let row_fill = if is_sel {
                                                BLUE.gamma_multiply(if dark { 0.24 } else { 0.12 })
                                            } else {
                                                paper
                                            };
                                            let row_stroke = if is_sel { BLUE } else { border };
                                            Frame::new()
                                                .fill(row_fill)
                                                .stroke(Stroke::new(1.0_f32, row_stroke))
                                                .corner_radius(8.0)
                                                .inner_margin(Margin::symmetric(8, 5))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        // Colored kind badge
                                                        let (badge_rect, badge_resp) =
                                                            ui.allocate_exact_size(
                                                                vec2(22.0, 22.0),
                                                                Sense::click(),
                                                            );
                                                        let rgb = [
                                                            m.color[0], m.color[1], m.color[2],
                                                        ];
                                                        let c = Color32::from_rgb(
                                                            rgb[0], rgb[1], rgb[2],
                                                        );
                                                        let fg = if is_light_rgb(rgb) {
                                                            Color32::from_rgb(24, 24, 27)
                                                        } else {
                                                            Color32::WHITE
                                                        };
                                                        let badge_txt = match m.kind {
                                                            MarkKind::Pin => pin_number(
                                                                marks_ref, idx,
                                                            )
                                                            .unwrap_or(1)
                                                            .to_string(),
                                                            MarkKind::Smear => "涂".into(),
                                                            MarkKind::Brush => "笔".into(),
                                                        };
                                                        ui.painter().circle_filled(
                                                            badge_rect.center(),
                                                            10.0,
                                                            c,
                                                        );
                                                        ui.painter().text(
                                                            badge_rect.center(),
                                                            Align2::CENTER_CENTER,
                                                            badge_txt,
                                                            FontId::proportional(11.5),
                                                            fg,
                                                        );
                                                        let title = match m.kind {
                                                            MarkKind::Pin => format!(
                                                                "标点 {}",
                                                                pin_number(marks_ref, idx)
                                                                    .unwrap_or(1)
                                                            ),
                                                            MarkKind::Smear => format!(
                                                                "{}色涂抹 {}",
                                                                color_name(rgb),
                                                                kind_ordinal(marks_ref, idx)
                                                            ),
                                                            MarkKind::Brush => format!(
                                                                "{}色画笔 {}",
                                                                color_name(rgb),
                                                                kind_ordinal(marks_ref, idx)
                                                            ),
                                                        };
                                                        let text_w =
                                                            (ui.available_width() - 80.0).max(56.0);
                                                        let label_resp = ui
                                                            .allocate_ui_with_layout(
                                                                vec2(text_w, 22.0),
                                                                Layout::left_to_right(
                                                                    Align::Center,
                                                                ),
                                                                |ui| {
                                                                    ui.add(
                                                                        Label::new(
                                                                            RichText::new(
                                                                                if m.note.is_empty()
                                                                                {
                                                                                    title
                                                                                } else {
                                                                                    format!(
                                                                                        "{title} · {}",
                                                                                        m.note
                                                                                    )
                                                                                },
                                                                            )
                                                                            .size(13.0),
                                                                        )
                                                                        .sense(Sense::click())
                                                                        .truncate(),
                                                                    )
                                                                },
                                                            )
                                                            .inner;
                                                        if badge_resp.clicked()
                                                            || label_resp.clicked()
                                                        {
                                                            select_req = Some(idx);
                                                        }
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if ui
                                                                    .small_button("×")
                                                                    .on_hover_text("删除此标记")
                                                                    .clicked()
                                                                {
                                                                    delete_req = Some(idx);
                                                                }
                                                                if ui
                                                                    .small_button("插词")
                                                                    .on_hover_text(
                                                                        "插入标记名称到下方提示词",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    insert_req = Some(idx);
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                            ui.add_space(4.0);
                                        }
                                    }
                                });

                            if let Some(idx) = select_req {
                                ed.selected = Some(idx);
                                ed.tool = AnnotateTool::Select;
                            }
                            if let Some(idx) = insert_req {
                                ed.insert_prompt_tag(idx);
                            }
                            if let Some(idx) = delete_req {
                                ed.delete_mark(idx);
                            }

                            // Optional note input for selected mark
                            if let Some(sel) = ed.selected {
                                if let Some(m) = ed.images[ed.active_image].marks.get_mut(sel) {
                                    ui.add_space(2.0);
                                    ui.add(
                                        TextEdit::singleline(&mut m.note)
                                            .hint_text("给选中标记添加说明（如：台灯、窗帘）…")
                                            .char_limit(120)
                                            .desired_width(f32::INFINITY),
                                    );
                                }
                            }

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(6.0);

                            ui.horizontal(|ui| {
                                section(ui, "洗图提示词");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .small_button("填入引导")
                                        .on_hover_text("插入常用局部修改提示词前缀")
                                        .clicked()
                                    {
                                        let prefix =
                                            "保持未标记区域不变，按图上标记位置修改：";
                                        if !ed.prompt.contains(prefix) {
                                            if ed.prompt.is_empty() {
                                                ed.prompt.push_str(prefix);
                                            } else {
                                                ed.prompt = format!("{prefix}{}", ed.prompt);
                                            }
                                        }
                                    }
                                });
                            });

                            let prompt_h = (ui.available_height() - 48.0).max(74.0);
                            prompt_box(
                                ui,
                                Id::new(("annotate-prompt", &ed.task_id)),
                                &mut ed.prompt,
                                ui.available_width(),
                                prompt_h,
                                "结合标点描述修改内容，例如：\n保持其他区域不变，将标点1的台灯换为极简落地灯，蓝紫色涂抹区域改为胡桃木书架。",
                                true,
                            );

                            ui.add_space(4.0);
                            let foot = if !ed.notice.is_empty() {
                                ed.notice.as_str()
                            } else {
                                "发送洗图时自动将标注合成到图片，原图保留用于 A/B 对比。"
                            };
                            ui.label(RichText::new(trim(foot, 46)).size(11.5).color(muted));
                        });
                    });
                });
            });

        match action {
            Some(true) => {
                let return_view = ed.return_view.clone();
                if let Some(t) = self
                    .st
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == ed.task_id && idle(t))
                {
                    if ed.commit_to_task(t) {
                        let total: usize = t.marks.len()
                            + t.extra_refs.iter().map(|r| r.marks.len()).sum::<usize>();
                        self.status = if total > 0 {
                            format!("已保存图片标点（共 {total} 处标记，洗图时自动生效）")
                        } else {
                            "已清空图片标点".into()
                        };
                        self.dirty();
                    }
                }
                self.restore_return_view(return_view);
            }
            Some(false) => {
                let return_view = ed.return_view.clone();
                self.restore_return_view(return_view);
            }
            None => {
                self.annotator = Some(ed);
            }
        }
    }

    fn restore_return_view(&mut self, view: ReturnView) {
        match view {
            ReturnView::None => {}
            ReturnView::Inspector(i) if i < self.st.tasks.len() => {
                self.panel = Some(Panel::Inspector(i));
            }
            ReturnView::Lightbox(i, custom) if i < self.st.tasks.len() => {
                self.view(i, custom);
            }
            _ => {}
        }
    }
}
