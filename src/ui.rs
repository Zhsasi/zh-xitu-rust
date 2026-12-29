use super::*;
mod annotate;
mod dialog;
mod wheel;
pub(crate) use annotate::{AnnotatorState, ReturnView};
pub(crate) use dialog::ConfirmRequest;
use eframe::egui::{Frame, *};
pub(crate) use wheel::Wheel;
const BLUE: Color32 = Color32::from_rgb(73, 91, 221);
const GREEN: Color32 = Color32::from_rgb(24, 158, 123);
const RED: Color32 = Color32::from_rgb(214, 78, 73);
fn palette(dark: bool) -> (Color32, Color32, Color32, Color32, Color32) {
    let c = Color32::from_rgb;
    if dark {
        (
            c(23, 26, 35),
            c(32, 36, 48),
            c(51, 57, 74),
            c(168, 179, 204),
            c(233, 238, 249),
        )
    } else {
        (
            c(244, 246, 251),
            Color32::WHITE,
            c(225, 229, 239),
            c(105, 115, 142),
            c(30, 38, 63),
        )
    }
}
pub fn style(ctx: &Context, dark: bool) {
    let mut fonts = FontDefinitions::default();
    let dir =
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts");
    for name in [
        "msyh.ttc",
        "msyh.ttf",
        "Deng.ttf",
        "simhei.ttf",
        "simsun.ttc",
        "msjh.ttc",
        "YuGothM.ttc",
    ] {
        if let Ok(raw) = fs::read(dir.join(name)) {
            fonts
                .font_data
                .insert("cjk".into(), FontData::from_owned(raw).into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.get_mut(&family).unwrap().push("cjk".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
    apply_theme(ctx, dark);
}
fn apply_theme(ctx: &Context, dark: bool) {
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
    let (bg, paper, border, muted, ink) = palette(dark);
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = paper;
    v.window_fill = paper;
    v.window_stroke = Stroke::new(1.0_f32, border);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, ink);
    v.widgets.inactive.weak_bg_fill = bg;
    v.widgets.inactive.bg_fill = bg;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, ink);
    v.widgets.hovered.weak_bg_fill = BLUE.gamma_multiply(0.16);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BLUE);
    v.extreme_bg_color = bg;
    v.faint_bg_color = bg;
    v.selection.bg_fill = BLUE.gamma_multiply(0.26);
    v.selection.stroke = Stroke::new(1.5_f32, if dark { Color32::LIGHT_BLUE } else { BLUE });
    v.weak_text_color = Some(muted);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
    ] {
        w.corner_radius = CornerRadius::same(6)
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8., 8.);
        s.spacing.button_padding = vec2(11., 6.);
        s.spacing.interact_size = vec2(34., 29.);
        s.spacing.text_edit_width = 240.;
        s.spacing.combo_width = 110.;
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.));
    });
}
fn primary_btn(ui: &mut Ui, s: impl Into<String>, width: f32, h: f32) -> bool {
    ui.add_sized(
        [width, h],
        Button::new(RichText::new(s.into()).color(Color32::WHITE).strong())
            .fill(BLUE)
            .corner_radius(8),
    )
    .clicked()
}
fn section(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).size(15.).strong());
}
fn dim(ui: &mut Ui, s: impl Into<String>) {
    ui.label(RichText::new(s.into()).weak().size(13.));
}
fn trim(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", truncate_chars(s, n))
    } else {
        s.to_string()
    }
}
fn status(t: &TaskItem, dark: bool) -> (&'static str, Color32) {
    let accent = if dark {
        Color32::from_rgb(150, 172, 255)
    } else {
        BLUE
    };
    match t.state.as_str() {
        "queued" => ("等待中", accent),
        "running" => ("生成中", accent),
        "error" => ("未完成", RED),
        "done" => ("已完成", GREEN),
        _ => ("待生成", Color32::from_rgb(125, 136, 165)),
    }
}
fn logo(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(34., 34.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 10, BLUE);
    let at = |x, y| r.min + vec2(x, y);
    p.circle_filled(at(23., 10.), 3., Color32::WHITE);
    p.line_segment(
        [at(8., 23.), at(15., 12.)],
        Stroke::new(3.4_f32, Color32::WHITE),
    );
    p.line_segment(
        [at(15., 12.), at(22., 24.)],
        Stroke::new(3.4_f32, Color32::WHITE),
    );
    p.line_segment(
        [at(20., 24.), at(27., 17.)],
        Stroke::new(3.4_f32, Color32::WHITE),
    );
}
fn tag(ui: &Ui, r: Rect, s: &str, right: bool) {
    let pos = if right {
        r.right_top() + vec2(-58., 8.)
    } else {
        r.min + vec2(8., 8.)
    };
    let b = Rect::from_min_size(pos, vec2(50., 23.));
    ui.painter()
        .rect_filled(b, 6, Color32::from_black_alpha(150));
    ui.painter().text(
        b.center(),
        Align2::CENTER_CENTER,
        s,
        FontId::proportional(12.),
        Color32::WHITE,
    );
}
fn compare(
    ui: &Ui,
    r: Rect,
    t: &mut TaskItem,
    cache: &mut Cache,
    big: bool,
    resp: &Response,
) -> bool {
    let mut changed = false;
    let Some(h) = active(t).map(|h| h.asset_id.clone()) else {
        cache.paint(ui, &t.src_asset_id, r, r, big);
        return false;
    };
    if let Some(pos) = resp
        .interact_pointer_pos()
        .filter(|_| resp.dragged() || resp.clicked())
    {
        let x = pos.x;
        t.compare_pos = (((x - r.left()) / r.width()).clamp(0., 1.) * 100.) as f64;
        changed = true;
    }
    let x = r.left() + r.width() * t.compare_pos as f32 / 100.;
    let mut left = r;
    left.max.x = x;
    let mut right = r;
    right.min.x = x;
    cache.paint(ui, &t.src_asset_id, r, left, big);
    cache.paint(ui, &h, r, right, big);
    let p = ui.painter();
    p.vline(x, r.y_range(), Stroke::new(2.0_f32, Color32::WHITE));
    let mid = pos2(x, r.center().y);
    p.circle_filled(mid, 13., BLUE);
    p.text(
        mid,
        Align2::CENTER_CENTER,
        "↔",
        FontId::proportional(16.),
        Color32::WHITE,
    );
    changed
}

impl App {
    pub(crate) fn show_api(&mut self) {
        self.draft = self.api.clone();
        if self.draft.profiles.is_empty() {
            self.draft = sanitize_profiles(&json!([{"name":"火山方舟 · Seedream"}]), None)
        }
        self.selected = self
            .draft
            .profiles
            .iter()
            .position(|p| p.id == self.draft.active_profile_id)
            .unwrap_or(0);
        self.panel = Some(Panel::Api)
    }
    pub(crate) fn toggle_theme(&mut self, ctx: &Context) {
        self.cfg.dark = !self.cfg.dark;
        apply_theme(ctx, self.cfg.dark);
        self.status = match atomic_write_json(&self.p.data_dir.join("settings.json"), &self.cfg) {
            Ok(()) => if self.cfg.dark {
                "已切换到深色模式"
            } else {
                "已切换到浅色模式"
            }
            .into(),
            Err(e) => format!("主题已切换，但未保存：{e}"),
        };
        ctx.request_repaint();
    }
    fn toolbar(&mut self, ctx: &Context) {
        let (_, paper, border, _, _) = palette(self.cfg.dark);
        TopBottomPanel::top("header")
            .frame(
                Frame::new()
                    .fill(paper)
                    .inner_margin(Margin::symmetric(20, 12))
                    .stroke(Stroke::new(1.0_f32, border)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.busy, |ui| {
                    ui.horizontal(|ui| {
                        logo(ui);
                        ui.label(RichText::new("ZH 洗图工具").size(20.).strong());
                        ui.add_space(6.);
                        ui.separator();
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "{}{}",
                                    if self.st.dirty { "●  " } else { "" },
                                    trim(&self.st.project_name, 12)
                                ))
                                .size(15.),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.st.project_path);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("设置").clicked() {
                                self.edit_cfg = self.cfg.clone();
                                self.panel = Some(Panel::Settings)
                            }
                            if ui
                                .button(if self.cfg.dark {
                                    "浅色模式"
                                } else {
                                    "深色模式"
                                })
                                .on_hover_text("切换外观，自动记住选择")
                                .clicked()
                            {
                                self.toggle_theme(ctx);
                            }
                            if ui.button("用量").clicked() {
                                self.stats = usage::build_usage_summary(&self.p, &self.api, None);
                                self.panel = Some(Panel::Usage)
                            }
                            if ui
                                .button(if get_active_profile(&self.api).is_some() {
                                    "API 管理"
                                } else {
                                    "配置 API"
                                })
                                .clicked()
                            {
                                self.show_api()
                            }
                            ui.separator();
                            if ui.button("保存").on_hover_text("Ctrl + S").clicked() {
                                self.save(false)
                            }
                            if ui.button("打开").on_hover_text("Ctrl + O").clicked() {
                                self.open()
                            }
                            if ui.button("项目").clicked() {
                                self.panel = Some(Panel::Recent)
                            }
                        });
                    });
                });
            });
    }
    fn sidebar(&mut self, ctx: &Context) {
        let (_, paper, border, _, _) = palette(self.cfg.dark);
        let waiting = self.pending();
        let checked = self
            .st
            .tasks
            .iter()
            .filter(|t| t.checked && idle(t))
            .count();
        let ready = self
            .st
            .tasks
            .iter()
            .filter(|t| t.checked && idle(t) && !t.prompt.trim().is_empty())
            .count();
        SidePanel::left("side")
            .resizable(false)
            .exact_width(288.)
            .frame(
                Frame::new()
                    .fill(paper)
                    .inner_margin(18)
                    .stroke(Stroke::new(1.0_f32, border)),
            )
            .show(ctx, |ui| {
                if self.busy {
                    ui.disable()
                }
                let w = ui.available_width();
                ui.horizontal(|ui| {
                    section(ui, "生成设置");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("提示词库").clicked() {
                            self.panel = Some(Panel::Templates)
                        }
                    })
                });
                ui.add_space(3.);
                let a = get_active_profile(&self.api);
                if ui
                    .add_sized(
                        [w, 36.],
                        Button::new(format!(
                            "{}    ›",
                            a.map(|p| trim(&p.name, 20))
                                .unwrap_or("选择 API 配置".into())
                        )),
                    )
                    .clicked()
                {
                    self.show_api()
                }
                ui.add_space(2.);
                dim(ui, "输出尺寸");
                ui.horizontal(|ui| {
                    for size in ["1K", "1.5K", "2K"] {
                        let on = self.st.size == size;
                        if ui
                            .add_enabled(
                                !self.locked(),
                                Button::new(size)
                                    .min_size(vec2((w - 16.) / 3., 32.))
                                    .selected(on),
                            )
                            .clicked()
                        {
                            self.st.size = size.into();
                            self.dirty()
                        }
                    }
                });
                ui.add_space(5.);
                section(ui, "批量提示词");
                let limit = (ui.available_height() - 266.).max(64.);
                let h = prompt_height(
                    ui,
                    bulk_prompt_id(),
                    &self.st.bulk_prompt,
                    w,
                    96_f32.min(limit),
                    limit,
                );
                if prompt_box(
                    ui,
                    bulk_prompt_id(),
                    &mut self.st.bulk_prompt,
                    w,
                    h,
                    "描述你想调整的内容，例如：\n保留空间布局，增强窗边自然光和材质细节。",
                    true,
                ) {
                    self.dirty()
                }
                ui.horizontal(|ui| {
                    for (txt, empty) in [("应用到已选", false), ("只填空白", true)] {
                        if ui
                            .add_enabled(
                                checked > 0 && !self.st.bulk_prompt.trim().is_empty(),
                                Button::new(txt).min_size(vec2((w - 8.) / 2., 32.)),
                            )
                            .clicked()
                        {
                            let mut n = 0;
                            for t in &mut self.st.tasks {
                                if t.checked && idle(t) && (!empty || t.prompt.trim().is_empty()) {
                                    t.prompt = self.st.bulk_prompt.clone();
                                    n += 1
                                }
                            }
                            self.status = format!("已应用到 {n} 个任务");
                            self.dirty()
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let half = (w - 8.) / 2.;
                    let attach =
                        Button::new(format!("附参考图 · {checked}")).min_size(vec2(half, 33.));
                    if ui
                        .add_enabled(checked > 0, attach)
                        .on_hover_text("从文件选择图片，添加到勾选的空闲任务")
                        .clicked()
                    {
                        self.pick(Import::Refs(None));
                    }
                    let paste = Button::new("粘贴参考图").min_size(vec2(half, 33.));
                    if ui
                        .add_enabled(checked > 0, paste)
                        .on_hover_text("Ctrl+Shift+V · 添加到所有已勾选的空闲任务（包括隐藏任务）")
                        .on_disabled_hover_text("请先勾选空闲任务")
                        .clicked()
                    {
                        self.paste(PasteTarget::Refs(None), native::sequence());
                    }
                });
                ui.add_space(3.);
                ui.separator();
                ui.horizontal(|ui| {
                    section(ui, "任务队列");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(format!("并发 {}", self.gate.limit))
                            .clicked()
                        {
                            self.edit_cfg = self.cfg.clone();
                            self.panel = Some(Panel::Settings)
                        }
                    })
                });
                dim(
                    ui,
                    format!(
                        "生成中  {}     等待  {}     {} IPM",
                        self.active, waiting, self.cfg.ipm
                    ),
                );
                if waiting > 0 || self.active > 0 {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                waiting > 0,
                                Button::new(if self.paused {
                                    "继续派发"
                                } else {
                                    "暂停派发"
                                }),
                            )
                            .clicked()
                        {
                            self.toggle_queue()
                        }
                        if ui
                            .add_enabled(waiting > 0, Button::new("取消等待"))
                            .clicked()
                        {
                            self.cancel()
                        }
                    });
                } else {
                    dim(ui, "仅提交已勾选且有提示词的任务")
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_enabled_ui(ready > 0, |ui| {
                        if primary_btn(
                            ui,
                            format!(
                                "{}   ·   {ready}",
                                if self.locked() {
                                    "加入队列"
                                } else {
                                    "开始洗图"
                                }
                            ),
                            w,
                            44.,
                        ) {
                            self.enqueue(None)
                        }
                    });
                });
            });
    }
    fn empty(&mut self, ui: &mut Ui) {
        let (_, paper, border, _, _) = palette(self.cfg.dark);
        let w = ui.available_width();
        let h = ui.available_height();
        let (r, _) = ui.allocate_exact_size(vec2(w, h - 4.), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 16, paper);
        p.rect_stroke(r, 16, Stroke::new(1.0_f32, border), StrokeKind::Inside);
        let center = r.center() - vec2(0., 65.);
        for (x, y, s, c) in [
            (-48., 2., -0.21, Color32::from_rgb(167, 182, 253)),
            (48., -1., 0.21, Color32::from_rgb(119, 210, 200)),
            (0., -10., 0., BLUE),
        ] {
            let at = |a: f32, b: f32| center + vec2(x, y) + emath::Rot2::from_angle(s) * vec2(a, b);
            let poly = |a: f32, b: f32| vec![at(-a, -b), at(a, -b), at(a, b), at(-a, b)];
            p.add(Shape::convex_polygon(
                poly(52., 39.),
                paper,
                Stroke::new(1.0_f32, border),
            ));
            p.add(Shape::convex_polygon(poly(46., 33.), c, Stroke::NONE));
            p.circle_filled(at(23., -14.), 7., Color32::from_white_alpha(220));
            p.add(Shape::convex_polygon(
                vec![at(-46., 19.), at(-15., -12.), at(26., 33.), at(-46., 33.)],
                Color32::from_white_alpha(180),
                Stroke::NONE,
            ));
            p.add(Shape::convex_polygon(
                vec![at(-12., 33.), at(19., 1.), at(46., 24.), at(46., 33.)],
                Color32::from_white_alpha(135),
                Stroke::NONE,
            ));
        }
        let mut area = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_max(pos2(r.left(), center.y + 59.), r.max))
                .layout(Layout::top_down(Align::Center)),
        );
        area.label(RichText::new("拖入图片，开始创作").strong().size(23.));
        dim(
            &mut area,
            "每张图片会单独创建一个主图任务。也可按 Ctrl+V 粘贴主图。",
        );
        area.add_space(12.);
        if primary_btn(&mut area, "＋ 添加图片", 148., 40.) {
            self.pick(Import::Each)
        }
    }
    fn list(&mut self, ui: &mut Ui) {
        let n = self.st.tasks.len();
        let done = self.st.tasks.iter().filter(|t| active(t).is_some()).count();
        let errors = self.st.tasks.iter().filter(|t| t.state == "error").count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("工作区").size(21.).strong());
            dim(ui, format!("{n} 个任务  /  {done} 已出图"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if n > 0 {
                    if primary_btn(ui, "＋ 添加图片", 112., 34.) {
                        self.pick(Import::Each)
                    }
                    let export =
                        ui.add_enabled_ui(done > 0, |ui| primary_btn(ui, "↓ 导出图片", 112., 34.));
                    if export.inner {
                        self.export(false, None)
                    }
                }
            })
        });
        ui.add_space(5.);
        if n == 0 {
            self.empty(ui);
            return;
        }
        ui.horizontal(|ui| {
            for (i, label) in [
                "全部".to_owned(),
                "未出图".into(),
                format!("失败 {errors}"),
                "已完成".into(),
            ]
            .into_iter()
            .enumerate()
            {
                ui.selectable_value(&mut self.filter, i, label);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self
                    .st
                    .tasks
                    .iter()
                    .filter(|t| selected_for_delete(t, self.filter))
                    .count();
                let danger = if self.cfg.dark {
                    Color32::from_rgb(255, 145, 142)
                } else {
                    RED
                };
                let delete = Button::new(RichText::new("删除已选").color(danger));
                if ui
                    .add_enabled(count > 0 && !self.pasting, delete)
                    .on_hover_text(format!("仅移除当前筛选下勾选的 {count} 个空闲任务"))
                    .clicked()
                {
                    self.confirm_dialog =
                        Some(ConfirmRequest::selected(&self.st.tasks, self.filter));
                }
                for (label, invert) in [("反选", true), ("全选", false)] {
                    if ui.button(label).clicked()
                        && select_visible(&mut self.st.tasks, self.filter, invert)
                    {
                        self.dirty()
                    }
                }
            })
        });
        let ids = self
            .st
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| shown(t, self.filter))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            dim(ui, "当前筛选下没有任务");
            return;
        }
        let cols = ((ui.available_width() - 10.) / 408.).floor().clamp(1., 4.) as usize;
        let mut cmd = None;
        let mut dirty = false;
        let reveal = std::mem::take(&mut self.reveal_last);
        ScrollArea::vertical()
            .id_salt(("list", self.filter))
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let gap = ui.spacing().item_spacing;
                let w = (ui.available_width() - 12. - (cols - 1) as f32 * gap.x) / cols as f32;
                let origin = ui.max_rect().min;
                let mut y = 0.;
                // Keep offscreen rows in the scroll range without loading their images.
                for row in ids.chunks(cols) {
                    let layout = card_row(ui, &self.st.tasks, row, w);
                    let height = CARD_BASE + layout.prompt;
                    if y <= viewport.bottom() && y + height >= viewport.top() {
                        for (col, &i) in row.iter().enumerate() {
                            let pos = origin + vec2(col as f32 * (w + gap.x), y);
                            let r = Rect::from_min_size(pos, vec2(w, height));
                            let t = &mut self.st.tasks[i];
                            let mut child = ui.new_child(
                                UiBuilder::new()
                                    .id_salt(&t.id)
                                    .max_rect(r.shrink(CARD_PAD))
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            let (action, changed) =
                                card(&mut child, r, t, &mut self.cache, self.cfg.dark, layout);
                            if let Some(a) = action {
                                cmd = Some((i, a))
                            }
                            dirty |= changed;
                        }
                    }
                    y += height + gap.y;
                }
                ui.set_min_height(y - gap.y);
                if reveal {
                    ui.scroll_to_rect(
                        Rect::from_min_size(origin + vec2(0., y - gap.y), Vec2::ZERO),
                        Some(Align::Max),
                    );
                }
            });
        if dirty {
            self.dirty()
        }
        if let Some((i, a)) = cmd {
            match a {
                Card::Inspect => self.panel = Some(Panel::Inspector(i)),
                Card::Paste => self.paste(PasteTarget::Refs(Some(i)), native::sequence()),
                Card::Run => self.enqueue(Some(i)),
                Card::View => self.view(i, None),
                Card::Download => self.export(false, Some(i)),
                Card::ViewImage(id) => self.view(i, Some(id)),
                Card::Annotate(img_idx) => self.open_annotator(i, img_idx, ReturnView::None),
                Card::Delete => {
                    self.confirm_dialog = Some(ConfirmRequest::single(&self.st.tasks[i]))
                }
            }
        }
    }
    fn view(&mut self, i: usize, id: Option<String>) {
        self.preview = Some((i, id));
        self.zoom = 1.;
        self.pan = Vec2::ZERO;
    }
}
fn prompt_box(
    ui: &mut Ui,
    key: Id,
    text: &mut String,
    w: f32,
    h: f32,
    hint: &str,
    enabled: bool,
) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(key)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    if !enabled {
        child.disable()
    }
    ui.painter()
        .rect_filled(r, 6, ui.visuals().extreme_bg_color);
    ui.painter().rect_stroke(
        r,
        6,
        ui.visuals().widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    ScrollArea::vertical()
        .id_salt(key)
        .max_height(h)
        .min_scrolled_height(h)
        .wheel_scroll_multiplier(Vec2::splat(wheel::prompt_multiplier(ui, key, r)))
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.add(
                TextEdit::multiline(text)
                    .id(key)
                    .frame(false)
                    .char_limit(16000)
                    .margin(8.)
                    .desired_rows(1)
                    .min_size(vec2(w - 16., h - 16.))
                    .desired_width(w - 16.)
                    .hint_text(hint),
            )
            .changed()
        })
        .inner
}
fn shown(t: &TaskItem, k: usize) -> bool {
    match k {
        1 => t.history.is_empty(),
        2 => t.state == "error",
        3 => !t.history.is_empty(),
        _ => true,
    }
}
fn selected_for_delete(t: &TaskItem, filter: usize) -> bool {
    t.checked && idle(t) && shown(t, filter)
}
fn select_visible(tasks: &mut [TaskItem], filter: usize, invert: bool) -> bool {
    let mut changed = false;
    for t in tasks.iter_mut().filter(|t| idle(t) && shown(t, filter)) {
        let checked = !invert || !t.checked;
        changed |= t.checked != checked;
        t.checked = checked;
    }
    changed
}
// Use task IDs rather than row positions: filtered and virtualized rows move around.
fn card_prompt_id(task_id: &str) -> Id {
    Id::new(("card-prompt", task_id))
}
fn inspector_prompt_id(task_id: &str) -> Id {
    Id::new(("inspector-prompt", task_id))
}
fn bulk_prompt_id() -> Id {
    Id::new("bulk-prompt")
}
fn paste_target(
    panel: Option<Panel>,
    focus: Option<Id>,
    shift: bool,
    tasks: &[TaskItem],
) -> Option<PasteTarget> {
    match panel {
        None if shift || focus == Some(bulk_prompt_id()) => Some(PasteTarget::Refs(None)),
        None => {
            let index = focus.and_then(|id| tasks.iter().position(|t| card_prompt_id(&t.id) == id));
            Some(index.map_or(PasteTarget::Main, |i| PasteTarget::Refs(Some(i))))
        }
        Some(Panel::Inspector(i)) => {
            let task = tasks.get(i)?;
            Some(if shift || focus == Some(inspector_prompt_id(&task.id)) {
                PasteTarget::Refs(Some(i))
            } else {
                PasteTarget::Main
            })
        }
        _ => None,
    }
}
const CARD_PAD: f32 = 13.;
// Header, combined preview and inputs, footer, three gaps and outer padding.
const CARD_BASE: f32 = 29. + 232. + 30. + 3. * 8. + 2. * CARD_PAD;

#[derive(Clone, Copy)]
struct CardRow {
    prompt: f32,
    inputs: bool,
}

fn prompt_height(ui: &Ui, key: Id, text: &str, width: f32, min: f32, max: f32) -> f32 {
    if text.is_empty() {
        return min;
    }
    let font = TextStyle::Body.resolve(ui.style());
    let wrap = (width - 16.).max(1.);
    let signature = Id::new((
        text,
        wrap.to_bits(),
        font.size.to_bits(),
        ui.ctx().pixels_per_point().to_bits(),
    ));
    let cache = key.with("height");
    if let Some((old, h)) = ui.data(|d| d.get_temp::<(Id, f32)>(cache)) {
        if old == signature {
            return h.clamp(min, max);
        }
    }
    let galley = ui
        .painter()
        .layout(text.to_owned(), font, Color32::WHITE, wrap);
    let h = galley.size().y.ceil() + 18.;
    ui.data_mut(|d| d.insert_temp(cache, (signature, h)));
    h.clamp(min, max)
}

fn card_row(ui: &Ui, tasks: &[TaskItem], row: &[usize], width: f32) -> CardRow {
    let mut layout = CardRow {
        prompt: 56.,
        inputs: false,
    };
    for &i in row {
        let t = &tasks[i];
        layout.inputs |= !t.extra_refs.is_empty();
        layout.prompt = layout.prompt.max(prompt_height(
            ui,
            card_prompt_id(&t.id),
            &t.prompt,
            width - 2. * CARD_PAD,
            56.,
            188.,
        ));
    }
    layout
}

const STRIP_HEIGHT: f32 = 60.;
enum Card {
    Download,
    ViewImage(String),
    Annotate(usize),
    Inspect,
    Paste,
    Run,
    Delete,
    View,
}
enum RefEdit {
    Remove,
    MakeMain,
    Earlier,
    Later,
}
fn edit_ref(t: &mut TaskItem, k: usize, op: RefEdit) -> bool {
    if !idle(t) || k == 0 || k > t.extra_refs.len() {
        return false;
    }
    match op {
        RefEdit::Remove => {
            t.extra_refs.remove(k - 1);
        }
        RefEdit::MakeMain => {
            let mut r = t.extra_refs.remove(k - 1);
            std::mem::swap(&mut t.src_asset_id, &mut r.asset_id);
            std::mem::swap(&mut t.file_name, &mut r.file_name);
            std::mem::swap(&mut t.mime, &mut r.mime);
            std::mem::swap(&mut t.marks, &mut r.marks);
            t.extra_refs.insert(0, r);
        }
        RefEdit::Earlier if k > 1 => t.extra_refs.swap(k - 1, k - 2),
        RefEdit::Later if k < t.extra_refs.len() => t.extra_refs.swap(k - 1, k),
        _ => return false,
    }
    true
}
fn reference_strip(
    ui: &mut Ui,
    t: &mut TaskItem,
    cache: &mut Cache,
    dark: bool,
) -> (Option<Card>, bool) {
    let (bg, _, border, muted, _) = palette(dark);
    let mut cmd = None;
    let mut edit = None;
    let (area, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
    // Fit even the tenth input without a separate scroll area stealing the wheel.
    let n = (1 + t.extra_refs.len()) as f32;
    let gap = if n > 6. { 4. } else { 6. };
    let width = ((area.width() + gap) / n - gap).min(76.);
    let images = std::iter::once((&t.src_asset_id, &t.file_name, &t.marks)).chain(
        t.extra_refs
            .iter()
            .map(|r| (&r.asset_id, &r.file_name, &r.marks)),
    );
    for (k, (id, name, marks)) in images.enumerate() {
        let rect = Rect::from_min_size(
            area.min + vec2(k as f32 * (width + gap), 0.),
            vec2(width, STRIP_HEIGHT),
        );
        let resp = ui.interact(rect, ui.id().with(("input", k)), Sense::click());
        let p = ui.painter();
        let accent = if dark {
            Color32::from_rgb(153, 178, 255)
        } else {
            BLUE
        };
        let color = if k == 0 || resp.hovered() {
            accent
        } else {
            border
        };
        p.rect_filled(rect, 6, bg);
        let mut pic = rect.shrink(3.);
        pic.max.y = rect.bottom() - 18.;
        if let Some(drawn) = cache.paint(ui, id, pic, pic, false) {
            annotate::paint_marks_overlay(ui, drawn, pic, marks, None, None, None, true);
        }
        if !marks.is_empty() {
            let dot = pos2(rect.right() - 8.0, rect.top() + 8.0);
            p.circle_filled(dot, 4.5, RED);
            p.circle_stroke(dot, 4.5, Stroke::new(1.0_f32, Color32::WHITE));
        }
        p.rect_stroke(
            rect,
            6,
            Stroke::new(if k == 0 { 1.5_f32 } else { 1.0_f32 }, color),
            StrokeKind::Inside,
        );
        let label = if k == 0 {
            "图1 主".into()
        } else {
            format!("图{}", k + 1)
        };
        p.text(
            rect.center_bottom() - vec2(0., 10.),
            Align2::CENTER_CENTER,
            &label,
            FontId::proportional(if width < 40. { 10.5 } else { 12. }),
            if k == 0 { accent } else { muted },
        );
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            cmd = Some(Card::ViewImage(id.clone()));
        }
        let mark_hint = if marks.is_empty() {
            String::new()
        } else {
            format!(" · 已标 {} 处", marks.len())
        };
        if idle(t) {
            resp.context_menu(|ui| {
                if ui.button("标点编辑").clicked() {
                    cmd = Some(Card::Annotate(k));
                    ui.close();
                }
                if k > 0 {
                    ui.separator();
                    for (text, op, enabled) in [
                        ("设为主图", RefEdit::MakeMain, true),
                        ("左移", RefEdit::Earlier, k > 1),
                        ("右移", RefEdit::Later, k < t.extra_refs.len()),
                        ("移除参考图", RefEdit::Remove, true),
                    ] {
                        if ui.add_enabled(enabled, Button::new(text)).clicked() {
                            edit = Some((k, op));
                            ui.close();
                        }
                    }
                }
            });
            resp.on_hover_text(if k > 0 {
                format!("{label} · {name}{mark_hint}\n点击放大，右键标点、设主图、排序或移除")
            } else {
                format!("{label} · {name}{mark_hint}\n点击放大，右键标点编辑")
            });
        } else {
            resp.on_hover_text(format!("{label} · {name}{mark_hint}\n点击放大"));
        }
    }
    (cmd, edit.is_some_and(|(k, op)| edit_ref(t, k, op)))
}
fn download_button(ui: &mut Ui, t: &TaskItem) -> bool {
    let Some(h) = active(t) else { return false };
    ui.button("下载成图")
        .on_hover_text(format!("选择文件夹，仅保存 V{} 原尺寸成图", h.version))
        .clicked()
}

fn card(
    ui: &mut Ui,
    r: Rect,
    t: &mut TaskItem,
    cache: &mut Cache,
    dark: bool,
    layout: CardRow,
) -> (Option<Card>, bool) {
    let (bg, paper, border, _, _) = palette(dark);
    let mut cmd = None;
    let mut changed = false;
    let p = ui.painter().with_clip_rect(ui.clip_rect());
    p.rect_filled(r, 12, paper);
    p.rect_stroke(
        r,
        12,
        Stroke::new(
            1.0_f32,
            if t.checked {
                BLUE.gamma_multiply(0.62)
            } else {
                border
            },
        ),
        StrokeKind::Inside,
    );
    let w = ui.available_width();
    let editable = idle(t);
    ui.horizontal(|ui| {
        changed |= ui
            .add_enabled(editable, Checkbox::without_text(&mut t.checked))
            .changed();
        ui.allocate_ui_with_layout(
            vec2(w - if active(t).is_some() { 260. } else { 168. }, 29.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(Label::new(RichText::new(&t.file_name).strong()).truncate())
                    .on_hover_text(&t.file_name);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled(editable, Button::new("×").small())
                .on_hover_text("移除")
                .clicked()
            {
                cmd = Some(Card::Delete)
            }
            let (st, c) = status(t, dark);
            ui.colored_label(c, st).on_hover_text(&t.msg);
            if t.state == "running" {
                ui.spinner();
            }
            if download_button(ui, t) {
                cmd = Some(Card::Download);
            }
        })
    });
    let height = if !layout.inputs {
        164. + STRIP_HEIGHT + ui.spacing().item_spacing.y
    } else {
        164.
    };
    let (pic, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click_and_drag());
    p.rect_filled(pic, 8, bg);
    if t.compare_mode && active(t).is_some() {
        changed |= compare(ui, pic, t, cache, false, &resp);
        tag(ui, pic, "原图", false);
        tag(ui, pic, "成图", true)
    } else if let Some(h) = active(t) {
        let mut a = pic;
        a.max.x = pic.center().x - 2.;
        let mut b = pic;
        b.min.x = pic.center().x + 2.;
        if let Some(drawn) = cache.paint(ui, &t.src_asset_id, a, a, false) {
            annotate::paint_marks_overlay(ui, drawn, a, &t.marks, None, None, None, true);
        }
        cache.paint(ui, &h.asset_id, b, b, false);
        tag(ui, a, "原图", false);
        annotate::mark_count_badge(ui, a, t.marks.len());
        tag(ui, b, &format!("V{}", h.version), true)
    } else {
        if let Some(drawn) = cache.paint(ui, &t.src_asset_id, pic, pic, false) {
            annotate::paint_marks_overlay(ui, drawn, pic, &t.marks, None, None, None, true);
        }
        tag(ui, pic, "原图", false);
        annotate::mark_count_badge(ui, pic, t.marks.len());
    }
    if resp.double_clicked() || (!t.compare_mode && resp.clicked()) {
        cmd = Some(Card::View)
    }
    if t.state == "error" {
        let mut b = pic;
        b.min.y = b.max.y - 28.;
        p.rect_filled(b, 4, Color32::from_black_alpha(205));
        p.text(
            b.left_center() + vec2(8., 0.),
            Align2::LEFT_CENTER,
            trim(&t.msg, (w / 14.) as usize - 2),
            FontId::proportional(13.),
            Color32::WHITE,
        );
        resp.on_hover_text(&t.msg);
    }
    if layout.inputs {
        let (action, edited) = reference_strip(ui, t, cache, dark);
        cmd = action.or(cmd);
        changed |= edited;
    }
    if prompt_box(
        ui,
        card_prompt_id(&t.id),
        &mut t.prompt,
        w,
        layout.prompt,
        "输入提示词，或在此粘贴参考图…",
        editable,
    ) {
        t.checked = true;
        changed = true
    }
    let total_marks = t.marks.len() + t.extra_refs.iter().map(|r| r.marks.len()).sum::<usize>();
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding = vec2(6., 5.);
        ui.spacing_mut().item_spacing.x = 4.;
        if ui
            .add_sized(
                [112., 29.],
                Button::new(format!(
                    "参考 {} / 历史 {}",
                    t.extra_refs.len() + 1,
                    t.history.len()
                ))
                .truncate(),
            )
            .clicked()
        {
            cmd = Some(Card::Inspect)
        }
        if ui
            .add_enabled(
                editable && t.extra_refs.len() < MAX_REF_IMAGES - 1,
                Button::new("贴参考"),
            )
            .on_hover_text("只给这一个任务粘贴参考图")
            .clicked()
        {
            cmd = Some(Card::Paste);
        }
        if !t.history.is_empty()
            && ui
                .add(Button::new("A/B").selected(t.compare_mode))
                .clicked()
        {
            t.compare_mode = !t.compare_mode;
            changed = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled(
                    editable && !t.prompt.trim().is_empty(),
                    Button::new(if t.history.is_empty() {
                        "生成"
                    } else {
                        "重绘"
                    }),
                )
                .clicked()
            {
                cmd = Some(Card::Run)
            }
            if ui.button("大图").clicked() {
                cmd = Some(Card::View)
            }
            let mark_label = if total_marks > 0 {
                format!("标点 {total_marks}")
            } else {
                "标点".into()
            };
            if ui
                .add_enabled(editable, Button::new(mark_label).selected(total_marks > 0))
                .on_hover_text("给图片打标点、涂抹或画笔标注（参考豆包生图）")
                .on_disabled_hover_text("任务排队或生成中，暂不可编辑标点")
                .clicked()
            {
                cmd = Some(Card::Annotate(0));
            }
        })
    });
    (cmd, changed)
}

impl App {
    fn api_panel(&mut self, ui: &mut Ui) {
        if !self.can_edit_api() {
            dim(
                ui,
                "队列运行时配置只读。请先暂停派发，并等待已提交任务和图片准备完成。",
            );
            ui.disable()
        }
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("apis")
                .width(275.)
                .selected_text(trim(&self.draft.profiles[self.selected].name, 24))
                .show_ui(ui, |ui| {
                    for (i, p) in self.draft.profiles.iter().enumerate() {
                        ui.selectable_value(&mut self.selected, i, &p.name);
                    }
                });
            if ui.button("新建").clicked() {
                self.draft.profiles.push(
                    sanitize_profiles(&json!([{"name":"新配置","id":uid()}]), None)
                        .profiles
                        .remove(0),
                );
                self.selected = self.draft.profiles.len() - 1
            }
            if ui
                .button("导入旧版")
                .on_hover_text("选择旧版 api-profiles.json 或导出的 API 配置")
                .clicked()
            {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("API 配置", &["json"])
                    .pick_file()
                {
                    if let Some(v) = read_json_safe(&f) {
                        let mut store = sanitize_profiles(
                            if v.is_array() { &v } else { &v["profiles"] },
                            v["activeProfileId"].as_str(),
                        );
                        if store.profiles.is_empty() {
                            self.status = "未找到可用配置".into()
                        } else {
                            if self.api.profiles.is_empty()
                                && self.draft.profiles.len() == 1
                                && self.draft.profiles[0].api_key.is_empty()
                            {
                                self.draft.profiles.clear()
                            }
                            self.selected = self.draft.profiles.len()
                                + store
                                    .profiles
                                    .iter()
                                    .position(|v| v.id == store.active_profile_id)
                                    .unwrap_or(0);
                            for mut a in store.profiles.drain(..) {
                                if self.draft.profiles.iter().any(|b| b.id == a.id) {
                                    a.id = uid()
                                }
                                self.draft.profiles.push(a)
                            }
                            self.status = "已读入草稿。请核对地址、密钥与模型，再保存并启用".into()
                        }
                    } else {
                        self.status = "无法读取配置".into()
                    }
                }
            }
            if ui.button("删除").clicked() {
                self.confirm_dialog =
                    Some(ConfirmRequest::profile(&self.draft.profiles[self.selected]));
            }
        });
        let a = &mut self.draft.profiles[self.selected];
        Grid::new(("api-fields", self.selected))
            .max_col_width(415.)
            .spacing(vec2(16., 9.))
            .show(ui, |ui| {
                for (label, s, secret) in [
                    ("配置名称", &mut a.name, false),
                    ("接口地址", &mut a.endpoint, false),
                    ("模型 ID", &mut a.model, false),
                    ("API Key", &mut a.api_key, true),
                    ("火山 AK（选填）", &mut a.volc_ak, true),
                    ("火山 SK（选填）", &mut a.volc_sk, true),
                ] {
                    ui.label(label);
                    ui.add(
                        TextEdit::singleline(s)
                            .password(secret)
                            .min_size(vec2(385., 20.))
                            .desired_width(394.)
                            .margin(7.),
                    );
                    ui.end_row();
                }
                ui.label("请求超时");
                ui.horizontal(|ui| {
                    ui.add(
                        DragValue::new(&mut a.timeout_sec)
                            .range(15..=600)
                            .suffix(" 秒"),
                    );
                    ui.checkbox(&mut a.watermark, "生成水印");
                });
                ui.end_row();
                ui.label("估算单价");
                ui.horizontal(|ui| {
                    ui.add(
                        DragValue::new(&mut a.unit_price)
                            .speed(0.01)
                            .range(0.0..=1e6)
                            .suffix(" 元/张"),
                    );
                    ui.label("参考预算");
                    ui.add(
                        DragValue::new(&mut a.budget_limit)
                            .range(0.0..=1e8)
                            .suffix(" 元"),
                    );
                });
                ui.end_row();
            });
        dim(ui,"密钥由 Windows 当前用户加密。图片将发往填写的地址，请确认服务商可信。火山 AK/SK 只用于主动查询余额。");
        let profile = a.clone();
        ui.horizontal(|ui| {
            if ui.button("测试连接").clicked() {
                self.status = "检测模型列表…".into();
                let p = profile.clone();
                let (c, tx) = (self.client.clone(), self.tx.clone());
                self.rt.spawn(async move {
                    tx.post(super::Event::Note(
                        probe(&c, &p).await.unwrap_or_else(|e| e),
                    ))
                });
            }
            if primary_btn(ui, "保存并启用", 146., 36.) {
                let a = &mut self.draft.profiles[self.selected];
                a.name = a.name.trim().into();
                a.endpoint = a.endpoint.trim().into();
                a.api_key = a.api_key.trim().into();
                a.model = a.model.trim().into();
                if a.name.is_empty() || a.model.is_empty() {
                    self.status = "请填写配置名称和模型".into();
                    return;
                }
                if let Err(e) = endpoint(&a.endpoint) {
                    self.status = e;
                    return;
                }
                a.updated_at = now_ms();
                self.draft.active_profile_id = a.id.clone();
                self.draft.updated_at = now_ms();
                match self.activate_draft() {
                    Ok(()) => {
                        self.panel = None;
                        self.status = "配置已加密保存".into()
                    }
                    Err(e) => self.status = e,
                }
            }
        });
    }
    fn settings(&mut self, ui: &mut Ui) {
        let cfg = &mut self.edit_cfg;
        ui.checkbox(&mut cfg.dark, "深色外观");
        ui.separator();
        ui.checkbox(
            &mut cfg.smart,
            "智能并发 · 遇到 429 减半，稳定成功后逐步恢复",
        );
        Grid::new("limits").spacing([18., 12.]).show(ui, |ui| {
            ui.label(if cfg.smart {
                "初始并发"
            } else {
                "固定并发"
            });
            ui.add(Slider::new(&mut cfg.initial, 1..=50));
            ui.end_row();
            if cfg.smart {
                ui.label("最高并发");
                ui.add(Slider::new(&mut cfg.max, 1..=50));
                ui.end_row()
            }
            ui.label("每分钟图片上限");
            ui.add(
                Slider::new(&mut cfg.ipm, 1..=600)
                    .logarithmic(true)
                    .suffix(" IPM"),
            );
            ui.end_row();
        });
        dim(ui,"每个请求生成一张。默认 5 并发、45 IPM 是软件设置，不代表账号配额。请根据控制台实际额度调整。限制适用于当前程序，其他客户端产生的用量不计入。超时不会自动重发。");
        if cfg.smart && cfg.max < cfg.initial {
            cfg.max = cfg.initial
        }
        if primary_btn(ui, "保存设置", 132., 36.) {
            if !cfg.smart {
                cfg.max = cfg.initial
            }
            cfg.normalize();
            match atomic_write_json(&self.p.data_dir.join("settings.json"), cfg) {
                Ok(()) => {
                    if self.cfg.dark != cfg.dark {
                        apply_theme(ui.ctx(), cfg.dark)
                    }
                    self.cfg = cfg.clone();
                    self.gate.limit = cfg.initial;
                    self.panel = None;
                    self.status = "设置已更新".into()
                }
                Err(e) => self.status = e,
            }
        }
    }
    fn library(&mut self, ui: &mut Ui) {
        let mut change = false;
        let mut list = self.templates.clone();
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.template_name)
                    .hint_text("模板名称")
                    .desired_width(185.),
            );
            if ui
                .add_enabled(
                    !self.st.bulk_prompt.trim().is_empty(),
                    Button::new("保存批量提示词"),
                )
                .clicked()
            {
                let now = now_ms();
                let name = if self.template_name.trim().is_empty() {
                    trim(&self.st.bulk_prompt, 18)
                } else {
                    self.template_name.clone()
                };
                list.insert(
                    0,
                    PromptTemplate {
                        id: uid(),
                        name,
                        content: self.st.bulk_prompt.clone(),
                        tag: String::new(),
                        pinned: true,
                        created_at: now,
                        updated_at: now,
                        used_at: now,
                    },
                );
                change = true;
                self.template_name.clear()
            }
            if ui.button("导入 JSON").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("模板", &["json"])
                    .pick_file()
                {
                    let v = read_json_safe(&f).unwrap_or_default();
                    if let Some(mut arr) =
                        sanitize_templates(if v.is_array() { &v } else { &v["templates"] })
                    {
                        list.append(&mut arr);
                        change = true
                    } else {
                        self.status = "模板格式错误".into()
                    }
                }
            }
            if ui.button("导出").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .set_file_name("templates.json")
                    .save_file()
                {
                    self.status = atomic_write_json(&f, &self.templates)
                        .map(|_| "模板已导出".to_string())
                        .unwrap_or_else(|e| e)
                }
            }
        });
        ui.add_space(2.);
        if self.templates.is_empty() {
            dim(
                ui,
                "先在左侧填写批量提示词，再保存为模板。也可导入旧版 prompt-templates.json。",
            )
        }
        for t in &self.templates {
            ui.separator();
            ui.horizontal(|ui| {
                section(ui, &trim(&t.name, 20));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("删除").clicked() {
                        self.confirm_dialog = Some(ConfirmRequest::template(t));
                    }
                    if ui.button("填入左侧").clicked() {
                        self.st.bulk_prompt = t.content.clone();
                        self.panel = None;
                        self.st.dirty = true;
                        self.autosave = Some(Instant::now())
                    }
                })
            });
            dim(ui, trim(&t.content, 130))
        }
        if change {
            self.save_templates(list);
        }
    }
    fn save_templates(&mut self, list: Vec<PromptTemplate>) {
        match write_templates_file(&self.p, &list) {
            Ok(()) => {
                self.templates = list;
                self.status = "提示词库已更新".into()
            }
            Err(e) => self.status = e,
        }
    }
    fn usage_panel(&mut self, ui: &mut Ui) {
        let data = &self.stats;
        Grid::new("usage")
            .spacing([19., 12.])
            .striped(true)
            .show(ui, |ui| {
                for s in ["全部配置", "请求", "出图", "失败", "Tokens", "估算费用"] {
                    ui.strong(s);
                }
                ui.end_row();
                for (label, k) in [("今天", "today"), ("本月", "month"), ("累计", "total")] {
                    let v = &data["overall"][k];
                    ui.label(label);
                    for key in ["requests", "images", "failed", "tokens", "estimatedCost"] {
                        ui.label(v[key].to_string());
                    }
                    ui.end_row()
                }
            });
        dim(
            ui,
            "今日及本月按最近 2000 条记录统计，估算金额仅供参考，请以服务商账单为准。",
        );
        if let Some(p) = get_active_profile(&self.api) {
            let v = &data["profiles"][&p.id];
            ui.separator();
            section(ui, &p.name);
            ui.label(format!(
                "累计出图 {} 张   ·   估算金额 {} 元   ·   预算 {} 元",
                v["total"]["images"], v["total"]["estimatedCost"], p.budget_limit
            ));
            if ui
                .add_enabled(profile_has_volc_creds(p), Button::new("查询火山余额"))
                .clicked()
            {
                let (c, paths, tx, id) = (
                    self.client.clone(),
                    self.p.clone(),
                    self.tx.clone(),
                    p.id.clone(),
                );
                self.status = "查询中…".into();
                self.rt.spawn(async move {
                    let r = usage::query_volc_balance(
                        &c,
                        &paths,
                        &json!({"profileId":id,"force":true}),
                    )
                    .await;
                    tx.post(super::Event::Note(
                        r["message"].as_str().unwrap_or("余额查询失败").into(),
                    ))
                });
            }
            if ui
                .add_enabled(self.active == 0, Button::new("清空当前配置统计"))
                .clicked()
                && confirm("清空当前配置的本地用量统计？")
            {
                if let Err(e) = usage::reset_usage_stats(&self.p, &p.id) {
                    self.status = e
                }
                self.stats = usage::build_usage_summary(&self.p, &self.api, None);
                return;
            }
        }
        if let Some(rows) = data["records"].as_array() {
            for r in rows {
                ui.separator();
                dim(
                    ui,
                    format!(
                        "{}    {}   ·   {} ms    {}",
                        r["profileName"].as_str().unwrap_or(""),
                        r["size"].as_str().unwrap_or(""),
                        r["durationMs"],
                        if r["ok"] == true {
                            "成功"
                        } else {
                            r["errorCode"].as_str().unwrap_or("失败")
                        }
                    ),
                )
            }
        }
    }
    fn inspect(&mut self, ui: &mut Ui, i: usize) {
        let t = &mut self.st.tasks[i];
        let can = idle(t);
        let mut changed = false;
        let mut add = false;
        let mut paste = false;
        let mut export = false;
        let mut show = None;
        let mut annotate_idx = None;
        ui.horizontal(|ui| {
            section(ui, &trim(&t.file_name, 17));
            if ui
                .add_enabled(
                    can && t.extra_refs.len() < MAX_REF_IMAGES - 1,
                    Button::new("＋ 添加参考图"),
                )
                .clicked()
            {
                add = true
            }
            paste = ui
                .add_enabled(
                    can && t.extra_refs.len() < MAX_REF_IMAGES - 1,
                    Button::new("粘贴参考图"),
                )
                .clicked();
        });
        if !t.msg.is_empty() {
            ui.colored_label(RED, &t.msg);
        }
        let mut action = None;
        let refs = std::iter::once(primary(t))
            .chain(t.extra_refs.clone())
            .collect::<Vec<_>>();
        for (k, r) in refs.iter().enumerate() {
            ui.horizontal(|ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(56., 48.), Sense::click());
                if let Some(drawn) = self.cache.paint(ui, &r.asset_id, rect, rect, false) {
                    annotate::paint_marks_overlay(
                        ui, drawn, rect, &r.marks, None, None, None, true,
                    );
                }
                if resp.clicked() {
                    show = Some(Some(r.asset_id.clone()))
                }
                let mark_badge = if r.marks.is_empty() {
                    String::new()
                } else {
                    format!(" [标{}]", r.marks.len())
                };
                ui.label(format!(
                    "图{}  {}{mark_badge}",
                    k + 1,
                    trim(&r.file_name, 14)
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(can, |ui| {
                        if k > 0 {
                            if ui.small_button("移除").clicked() {
                                action = Some((k, RefEdit::Remove))
                            }
                            if ui.small_button("设主图").clicked() {
                                action = Some((k, RefEdit::MakeMain))
                            }
                            if k > 1 && ui.small_button("上移").clicked() {
                                action = Some((k, RefEdit::Earlier))
                            }
                        }
                        if ui.small_button("插标签").clicked() {
                            t.prompt.push_str(&format!("图{}", k + 1));
                            changed = true
                        }
                        let btn_text = if r.marks.is_empty() {
                            "标点".to_string()
                        } else {
                            format!("标点 {}", r.marks.len())
                        };
                        if ui
                            .add(Button::new(btn_text).small().selected(!r.marks.is_empty()))
                            .on_hover_text("打开图片标点编辑器（选择、涂抹、画笔）")
                            .clicked()
                        {
                            annotate_idx = Some(k);
                        }
                    })
                });
            });
        }
        if let Some((k, op)) = action {
            changed |= edit_ref(t, k, op);
        }
        changed |= ui
            .add_enabled(
                can,
                TextEdit::multiline(&mut t.prompt)
                    .id(inspector_prompt_id(&t.id))
                    .hint_text("输入提示词，或在此粘贴参考图…")
                    .desired_width(f32::INFINITY)
                    .desired_rows(4)
                    .char_limit(16000),
            )
            .changed();
        ui.separator();
        ui.horizontal(|ui| {
            section(ui, "历史版本");
            if ui.button("查看大图").clicked() {
                show = Some(None)
            }
            if ui
                .add_enabled(active(t).is_some(), Button::new("导出当前版本"))
                .clicked()
            {
                export = true
            }
        });
        let mut delete = None;
        for (k, h) in t.history.iter().enumerate().rev() {
            ui.horizontal(|ui| {
                let (r, response) = ui.allocate_exact_size(vec2(76., 58.), Sense::click());
                self.cache.paint(ui, &h.asset_id, r, r, false);
                if response.clicked() {
                    show = Some(Some(h.asset_id.clone()))
                }
                changed |= ui
                    .selectable_value(
                        &mut t.active_index,
                        k as i32,
                        format!("V{} · {}", h.version, h.size),
                    )
                    .changed();
                ui.label(trim(&h.prompt, 12)).on_hover_text(&h.prompt);
                if ui.add_enabled(can, Button::new("复用")).clicked() {
                    t.prompt = h.prompt.clone();
                    changed = true
                }
                if ui
                    .add_enabled(can && !self.pasting, Button::new("删除"))
                    .clicked()
                {
                    delete = Some(k);
                }
            });
        }
        if let Some(k) = delete {
            self.confirm_dialog = Some(ConfirmRequest::history(t, k));
        }
        if changed {
            self.dirty()
        }
        if paste {
            self.paste(PasteTarget::Refs(Some(i)), native::sequence())
        }
        if add {
            self.pick(Import::Refs(Some(i)))
        }
        if export {
            self.export(false, Some(i))
        }
        if let Some(id) = show {
            self.view(i, id)
        }
        if let Some(k) = annotate_idx {
            self.open_annotator(i, k, ReturnView::Inspector(i));
        }
    }
    fn project_panel(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("新建项目").clicked() {
                self.switch(None)
            }
            if ui.button("另存为…").clicked() {
                self.panel = None;
                self.save(true)
            }
            if ui.button("导出全部历史").clicked() {
                self.export(true, None)
            }
            if ui.button("清空最近记录").clicked() {
                clear_recent_projects(&self.p, "");
                self.recent.clear()
            }
        });
        ui.separator();
        section(ui, "最近项目");
        if self.recent.is_empty() {
            dim(ui, "还没有打开或保存过项目。")
        }
        for v in self.recent.clone() {
            if ui
                .add_enabled(
                    v["exists"] == true,
                    Button::new(v["name"].as_str().unwrap_or("未命名")),
                )
                .clicked()
            {
                self.switch(v["path"].as_str().map(PathBuf::from))
            }
            dim(ui, v["path"].as_str().unwrap_or(""))
        }
        dim(ui, format!("本地数据：{}", self.p.data_dir.display()));
        if ui
            .add_enabled(
                !self.locked() && !self.pasting,
                Button::new("清理未使用缓存…"),
            )
            .clicked()
            && self.flush()
        {
            match unused_files(&self.p, &self.st) {
                Ok(files) if files.is_empty() => self.status = "没有未使用的缓存".into(),
                Ok(files) => {
                    let size: u64 = files
                        .iter()
                        .map(|f| f.metadata().map(|m| m.len()).unwrap_or(0))
                        .sum();
                    if confirm(&format!("清理 {} 个当前工作区未引用的图片缓存（{:.1} MiB）？\n不会删除 .xitu 项目和导入前的原文件。旧的未保存工作区将无法依赖这些缓存恢复。",files.len(),size as f64/1048576.)){let count=files.iter().filter(|p|fs::remove_file(p).is_ok()).count();self.status=format!("已清理 {count} / {} 个图片缓存",files.len())}
                }
                Err(e) => self.status = e,
            }
        }
        if ui.button("打开数据目录").clicked() {
            let _ = std::process::Command::new("explorer.exe")
                .arg(&self.p.data_dir)
                .spawn();
        }
    }
    fn modal(&mut self, ctx: &Context) {
        let Some(panel) = self.panel else { return };
        let title = match panel {
            Panel::Usage => "用量与余额",
            Panel::Settings => "性能与外观",
            Panel::Api => "API 管理",
            Panel::Templates => "提示词库",
            Panel::Inspector(_) => "任务详情",
            Panel::Recent => "项目管理",
        };
        // Keep panel dialogs below strict confirmations, even when both layers are raised
        // by the same click and the confirmation was previously opened from another panel.
        let id = Id::new(title);
        let resp = Modal::new(id)
            .area(Modal::default_area(id).order(Order::Middle))
            .frame(
                Frame::window(&ctx.style())
                    .inner_margin(22)
                    .corner_radius(16),
            )
            .show(ctx, |ui| {
                ui.set_width(560.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).size(20.).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            self.panel = None
                        }
                    })
                });
                ui.separator();
                ScrollArea::vertical()
                    .max_height(ctx.screen_rect().height() - 200.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!self.busy, |ui| match panel {
                            Panel::Api => self.api_panel(ui),
                            Panel::Usage => self.usage_panel(ui),
                            Panel::Settings => self.settings(ui),
                            Panel::Templates => self.library(ui),
                            Panel::Inspector(i) => self.inspect(ui, i),
                            Panel::Recent => self.project_panel(ui),
                        });
                    });
                ui.separator();
                dim(ui, trim(&self.status, 125));
            });
        if self.confirm_dialog.is_none() && resp.should_close() {
            self.panel = None
        }
    }
    fn lightbox(&mut self, ctx: &Context) {
        let Some((i, custom)) = self.preview.clone() else {
            return;
        };
        let t = &mut self.st.tasks[i];
        let mut changed = false;
        let mut download = false;
        let mut open_annotate = None;
        let editable = idle(t);
        let target_img_idx = match &custom {
            None => Some(0usize),
            Some(id) if *id == t.src_asset_id => Some(0usize),
            Some(id) => t
                .extra_refs
                .iter()
                .position(|r| r.asset_id == *id)
                .map(|p| p + 1),
        };
        let resp = Modal::new(Id::new("large")).show(ctx, |ui| {
            let size = ctx.screen_rect().size() - vec2(84., 108.);
            ui.set_width(size.x);
            ui.horizontal(|ui| {
                let name = custom
                    .as_ref()
                    .and_then(|id| t.extra_refs.iter().find(|r| r.asset_id == *id))
                    .map_or(&t.file_name, |r| &r.file_name);
                let name_width = (size.x - 620.).max(120.);
                ui.allocate_ui_with_layout(
                    vec2(name_width, 29.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(Label::new(RichText::new(name).size(15.).strong()).truncate())
                            .on_hover_text(name);
                    },
                );
                if let Some(img_idx) = target_img_idx {
                    let count = if img_idx == 0 {
                        t.marks.len()
                    } else {
                        t.extra_refs[img_idx - 1].marks.len()
                    };
                    let label = if count > 0 {
                        format!("标点编辑 ({count})")
                    } else {
                        "标点编辑".into()
                    };
                    if ui
                        .add_enabled(editable, Button::new(label).selected(count > 0))
                        .on_hover_text("对该图片进行标点、涂抹或画笔标注")
                        .clicked()
                    {
                        open_annotate = Some(img_idx);
                    }
                }
                if custom.is_none() && !t.history.is_empty() {
                    download = download_button(ui, t);
                    if ui
                        .add(Button::new("A/B 滑动对比").selected(t.compare_mode))
                        .clicked()
                    {
                        t.compare_mode = !t.compare_mode;
                        changed = true;
                        self.zoom = 1.;
                        self.pan = Vec2::ZERO
                    }
                }
                if !t.compare_mode || custom.is_some() {
                    ui.add(Slider::new(&mut self.zoom, 1.0..=5.0).suffix(" ×"));
                    if ui.button("复位").clicked() {
                        self.zoom = 1.;
                        self.pan = Vec2::ZERO
                    }
                }
                if ui.button("关闭  Esc").clicked() {
                    self.preview = None
                }
            });
            let (r, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
            ui.painter()
                .rect_filled(r, 8, Color32::from_rgb(18, 21, 29));
            if custom.is_none() && t.compare_mode && active(t).is_some() {
                changed |= compare(ui, r, t, &mut self.cache, true, &response);
                tag(ui, r, "原图", false);
                tag(ui, r, "成图", true)
            } else {
                if response.hovered() {
                    self.zoom =
                        (self.zoom + ctx.input(|i| i.smooth_scroll_delta.y) * 0.005).clamp(1., 5.)
                }
                self.pan += response.drag_delta();
                let cap = r.size() * (self.zoom - 1.) * 0.5;
                self.pan = self.pan.clamp(-cap, cap);
                let id = custom
                    .as_ref()
                    .or_else(|| active(t).map(|h| &h.asset_id))
                    .unwrap_or(&t.src_asset_id);
                let drawn = self.cache.paint(
                    ui,
                    id,
                    Rect::from_center_size(r.center() + self.pan, r.size() * self.zoom),
                    r,
                    true,
                );
                if let Some(drawn) = drawn {
                    let marks_opt = if custom.is_none() && active(t).is_some() {
                        None
                    } else if *id == t.src_asset_id {
                        Some(&t.marks)
                    } else {
                        t.extra_refs
                            .iter()
                            .find(|ref_item| ref_item.asset_id == *id)
                            .map(|ref_item| &ref_item.marks)
                    };
                    if let Some(marks) = marks_opt {
                        annotate::paint_marks_overlay(ui, drawn, r, marks, None, None, None, false);
                    }
                }
            }
        });
        if download {
            self.export(false, Some(i));
        }
        if resp.should_close() {
            self.preview = None
        }
        if let Some(img_idx) = open_annotate {
            self.open_annotator(i, img_idx, ReturnView::Lightbox(i, custom.clone()));
        }
        if changed {
            self.dirty()
        }
    }
}
impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &Context, raw: &mut RawInput) {
        if self.preview.is_some()
            || self.annotator.is_some()
            || self.confirm_dialog.is_some()
            || !raw.focused
        {
            self.wheel = Wheel::default();
        } else {
            self.wheel.capture(raw, (self.panel, self.filter));
        }
    }

    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.wheel.apply(ctx);
        let old_dark = self.cfg.dark;
        self.receive();
        let confirming = self.confirm_dialog.is_some();
        if let Some((seq, shift)) = native::take_paste() {
            if !confirming && self.preview.is_none() && self.annotator.is_none() {
                if let Some(target) = paste_target(
                    self.panel,
                    ctx.memory(|m| m.focused()),
                    shift,
                    &self.st.tasks,
                ) {
                    self.paste(target, seq);
                }
            }
        }
        self.cache.pump(ctx, self.wheel.moving());
        let now = Instant::now();
        if ctx.input(|i| i.viewport().close_requested()) {
            if confirming && !self.check {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else {
                self.paused = true;
                if self.busy || self.pasting || self.active > 0 {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.paused = true;
                    self.status = "已暂停派发。请等待已发出的请求或文件操作结束再关闭。".into()
                } else if !self.flush() {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    alert(&self.status)
                }
            }
        }
        if !confirming
            && !self.busy
            && self.panel.is_none()
            && self.preview.is_none()
            && self.annotator.is_none()
        {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            if !files.is_empty() {
                self.drop_files(files)
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
                self.save(false)
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
                self.open()
            }
        }
        if self.autosave.is_some_and(|x| x <= now) {
            self.flush();
        }
        if !self.paused && self.pending() > 0 {
            self.step();
        }
        self.toolbar(ctx);
        let (bg, paper, border, _, _) = palette(self.cfg.dark);
        TopBottomPanel::bottom("footer")
            .frame(
                Frame::new()
                    .fill(paper)
                    .inner_margin(Margin::symmetric(18, 7))
                    .stroke(Stroke::new(1.0_f32, border)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.busy || self.preparing {
                        ui.spinner();
                    } else {
                        let (r, _) = ui.allocate_exact_size(vec2(10., 12.), Sense::hover());
                        ui.painter().circle_filled(
                            r.center(),
                            4.,
                            if self.autosave.is_some() { BLUE } else { GREEN },
                        );
                    }
                    let text = if self.gate.until > now {
                        format!(
                            "限流冷却 {} 秒 · {}",
                            (self.gate.until - now).as_secs() + 1,
                            self.status
                        )
                    } else {
                        self.status.clone()
                    };
                    ui.add(
                        Label::new(trim(&text, ((ui.available_width() - 215.) / 14.) as usize))
                            .truncate(),
                    )
                    .on_hover_text(&text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        dim(
                            ui,
                            if self.avg.1 > 0 {
                                format!(
                                    "本批 {} 张  ·  平均 {:.1} 秒",
                                    self.avg.1,
                                    self.avg.0 as f32 / self.avg.1 as f32 / 1000.
                                )
                            } else {
                                format!("NATIVE   /   {}", APP_VERSION)
                            },
                        )
                    });
                });
            });
        self.sidebar(ctx);
        CentralPanel::default()
            .frame(Frame::new().inner_margin(20).fill(bg))
            .show(ctx, |ui| {
                if self.busy {
                    ui.disable()
                }
                self.list(ui)
            });
        if self.annotator.is_some() {
            self.annotator_modal(ctx)
        } else if self.preview.is_some() {
            self.lightbox(ctx)
        } else {
            self.modal(ctx)
        }
        if self.confirm_dialog.is_some() {
            if !confirming {
                ctx.memory_mut(|m| m.stop_text_input());
            }
            self.show_confirm_dialog(ctx);
        }
        wheel::finish_frame(ctx);
        native::input_mode(
            self.confirm_dialog.is_none()
                && self.preview.is_none()
                && self.annotator.is_none()
                && matches!(self.panel, None | Some(Panel::Inspector(_))),
        );
        if old_dark != self.cfg.dark {
            native::title_theme(frame, self.cfg.dark);
            ctx.request_repaint();
        }
        if let Some(x) = self.autosave {
            ctx.request_repaint_after(x.saturating_duration_since(Instant::now()));
        }
        if !self.paused && self.pending() > 0 {
            ctx.request_repaint_after(Duration::from_millis(85));
        }
        if self.check {
            self.frames += 1;
            ctx.request_repaint_after(Duration::from_millis(60));
            if self.frames == 12 {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()))
            }
            if let Some(im) = ctx.input(|i| {
                i.events.iter().find_map(|e| {
                    if let egui::Event::Screenshot { image, .. } = e {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            }) {
                let bytes: Vec<u8> = im.pixels.iter().flat_map(|p| p.to_array()).collect();
                let _ = image::save_buffer(
                    self.p.data_dir.join("preview.png"),
                    &bytes,
                    im.width() as u32,
                    im.height() as u32,
                    image::ColorType::Rgba8,
                );
                ctx.send_viewport_cmd(ViewportCommand::Close)
            }
            if self.frames > 100 {
                ctx.send_viewport_cmd(ViewportCommand::Close)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample_task(name: &str) -> TaskItem {
        task(ExtraRef {
            id: uid(),
            asset_id: name.to_owned(),
            file_name: name.to_owned(),
            mime: "image/png".into(),
            marks: vec![],
        })
    }
    #[test]
    fn prompt_rows_follow_content_width_and_reference_count() {
        let ctx = Context::default();
        let mut tasks = [sample_task("first"), sample_task("second")];
        let _ = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let row = |tasks: &[TaskItem], w| card_row(ui, tasks, &[0, 1], w);
                let compact = row(&tasks, 408.);
                assert!(!compact.inputs);
                tasks[1].extra_refs.push(ExtraRef {
                    id: uid(),
                    asset_id: "input.png".into(),
                    file_name: "input.png".into(),
                    mime: "image/png".into(),
                    marks: vec![],
                });
                tasks[1].prompt = "natural light ".repeat(18);
                let wrapped = row(&tasks, 408.);
                assert!(wrapped.inputs);
                assert!(wrapped.prompt > row(&tasks, 760.).prompt);
                assert_eq!(card_row(ui, &tasks, &[0], 408.).prompt, compact.prompt);
                tasks[1].prompt = "line\n".repeat(50);
                assert_eq!(row(&tasks, 408.).prompt, 188.);
                tasks[1].prompt.clear();
                assert_eq!(row(&tasks, 408.).prompt, compact.prompt);
                tasks[1].extra_refs.clear();
            });
        });
    }

    #[test]
    fn clicking_in_and_out_of_prompt_switches_paste_destination() {
        let ctx = Context::default();
        let tasks = vec![sample_task("first"), sample_task("second")];
        let mut text = String::new();
        let mut frame = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 480.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    prompt_box(
                        ui,
                        card_prompt_id(&tasks[1].id),
                        &mut text,
                        320.,
                        61.,
                        "prompt",
                        true,
                    );
                });
            });
            paste_target(None, ctx.memory(|m| m.focused()), false, &tasks)
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        frame(vec![]);
        assert_eq!(
            frame(click(pos2(38., 32.))),
            Some(PasteTarget::Refs(Some(1)))
        );
        assert_eq!(
            frame(vec![egui::Event::Paste("test".to_owned())]),
            Some(PasteTarget::Refs(Some(1)))
        );
        assert_eq!(frame(click(pos2(410., 220.))), Some(PasteTarget::Main));
        assert_eq!(text, "test");
    }
    #[test]
    fn paste_uses_prompt_focus_and_stable_task_id() {
        let mut tasks = vec![sample_task("a"), sample_task("b")];
        tasks[1].checked = false;
        let id = Some(card_prompt_id(&tasks[1].id));
        assert_eq!(
            paste_target(None, id, false, &tasks),
            Some(PasteTarget::Refs(Some(1)))
        );
        tasks.swap(0, 1);
        assert_eq!(
            paste_target(None, id, false, &tasks),
            Some(PasteTarget::Refs(Some(0)))
        );
        assert_eq!(
            paste_target(None, None, false, &tasks),
            Some(PasteTarget::Main)
        );
        assert_eq!(
            paste_target(None, Some(Id::new("other")), false, &tasks),
            Some(PasteTarget::Main)
        );
        assert_eq!(
            paste_target(None, Some(bulk_prompt_id()), false, &tasks),
            Some(PasteTarget::Refs(None))
        );
        assert_eq!(
            paste_target(None, None, true, &tasks),
            Some(PasteTarget::Refs(None))
        );
        let panel = Some(Panel::Inspector(1));
        assert_eq!(
            paste_target(
                panel,
                Some(inspector_prompt_id(&tasks[1].id)),
                false,
                &tasks
            ),
            Some(PasteTarget::Refs(Some(1)))
        );
        assert_eq!(
            paste_target(panel, None, false, &tasks),
            Some(PasteTarget::Main)
        );
        assert_eq!(paste_target(Some(Panel::Api), None, false, &tasks), None);
    }
    #[test]
    fn invert_and_delete_preserve_hidden_and_busy_tasks() {
        let mut tasks: Vec<_> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(sample_task)
            .collect();
        tasks[0].state = "error".into();
        tasks[1].state = "error".into();
        tasks[1].checked = false;
        tasks[3].state = "queued".into();
        tasks[4].state = "running".into();
        assert!(select_visible(&mut tasks, 2, true));
        assert_eq!(
            tasks.iter().map(|t| t.checked).collect::<Vec<_>>(),
            [false, true, true, true, true]
        );
        let ids = dialog::selected_ids(&tasks, 2);
        dialog::remove_tasks(&mut tasks, &ids);
        assert_eq!(
            tasks
                .iter()
                .map(|t| t.file_name.as_str())
                .collect::<Vec<_>>(),
            ["a", "c", "d", "e"]
        );
        assert!(select_visible(&mut tasks, 0, false));
        assert!(select_visible(&mut tasks, 0, true));
        assert_eq!(
            tasks.iter().map(|t| t.checked).collect::<Vec<_>>(),
            [false, false, true, true]
        );
        let ids = dialog::selected_ids(&tasks, 0);
        dialog::remove_tasks(&mut tasks, &ids);
        assert_eq!(tasks.len(), 4);
    }
    #[test]
    fn inline_references_follow_submission_order() {
        let img = |name: &str| ExtraRef {
            id: uid(),
            asset_id: name.to_owned(),
            file_name: name.to_owned(),
            mime: "image/png".into(),
            marks: vec![],
        };
        let mut t = task(img("a"));
        t.extra_refs = vec![img("b"), img("c")];
        assert!(edit_ref(&mut t, 1, RefEdit::Later));
        assert!(edit_ref(&mut t, 1, RefEdit::MakeMain));
        assert_eq!(t.src_asset_id, "c");
        assert_eq!(t.extra_refs[0].asset_id, "a");
        assert!(edit_ref(&mut t, 1, RefEdit::Remove));
        assert_eq!(t.extra_refs[0].asset_id, "b");
        assert!(!edit_ref(&mut t, 0, RefEdit::Remove));
        t.state = "queued".into();
        assert!(!edit_ref(&mut t, 1, RefEdit::Remove));
    }
}
