use super::*;
use std::collections::HashSet;

// Freeze the target set at click time: the queue may finish more jobs while we wait.
pub(super) fn selected_ids(tasks: &[TaskItem], filter: usize) -> HashSet<String> {
    tasks
        .iter()
        .filter(|t| selected_for_delete(t, filter))
        .map(|t| t.id.clone())
        .collect()
}
pub(super) fn remove_tasks(tasks: &mut Vec<TaskItem>, ids: &HashSet<String>) -> usize {
    let before = tasks.len();
    tasks.retain(|t| !idle(t) || !ids.contains(&t.id));
    before - tasks.len()
}

enum Target {
    Queue {
        tasks: HashSet<String>,
        profile: String,
        endpoint: String,
        model: String,
        action: &'static str,
    },
    Tasks(HashSet<String>),
    History {
        task: String,
        index: usize,
        id: String,
    },
    Profile(String),
    Template(String),
}

pub(crate) struct ConfirmRequest {
    title: &'static str,
    question: String,
    detail: &'static str,
    target: Target,
}
impl ConfirmRequest {
    pub(crate) fn queue(
        tasks: HashSet<String>,
        single: Option<&TaskItem>,
        api: &ApiProfile,
    ) -> Self {
        let (title, action, subject) = match single {
            Some(t) if !t.history.is_empty() => (
                "重绘图片",
                "确认重绘",
                format!("重绘「{}」", trim(&t.file_name, 32)),
            ),
            Some(t) => (
                "生成图片",
                "确认生成",
                format!("生成「{}」", trim(&t.file_name, 32)),
            ),
            None => (
                "加入队列",
                "加入队列",
                format!("将 {} 个任务加入队列", tasks.len()),
            ),
        };
        Self {
            title,
            question: format!(
                "确定{subject}吗？\n发送至：{}\n模型：{}",
                api.endpoint, api.model
            ),
            detail: "将向上述接口发送图片和提示词，可能产生费用。已提交的请求无法撤回。",
            target: Target::Queue {
                tasks,
                profile: api.id.clone(),
                endpoint: api.endpoint.clone(),
                model: api.model.clone(),
                action,
            },
        }
    }
    pub(super) fn single(t: &TaskItem) -> Self {
        Self {
            title: "删除任务",
            question: format!("确定删除「{}」及其成图历史吗？", trim(&t.file_name, 32)),
            detail: "仅从工作区移除，不会删除原始文件。",
            target: Target::Tasks(HashSet::from([t.id.clone()])),
        }
    }
    pub(crate) fn selected(tasks: &[TaskItem], filter: usize) -> Self {
        let ids = selected_ids(tasks, filter);
        Self {
            title: "删除已选任务",
            question: format!("确定删除选中的 {} 个任务及其成图历史吗？", ids.len()),
            detail:
                "仅移除当前筛选下的空闲任务。原始文件、隐藏任务和正在排队或生成的任务不受影响。",
            target: Target::Tasks(ids),
        }
    }
    pub(crate) fn history(t: &TaskItem, index: usize) -> Self {
        let h = &t.history[index];
        Self {
            title: "删除历史版本",
            question: format!(
                "确定删除「{}」的 V{} 成图吗？",
                trim(&t.file_name, 28),
                h.version
            ),
            detail: "仅移除这一版成图，主图和其他版本会保留。",
            target: Target::History {
                task: t.id.clone(),
                index,
                id: h.id.clone(),
            },
        }
    }
    pub(super) fn profile(p: &ApiProfile) -> Self {
        Self {
            title: "删除 API 配置",
            question: format!("确定删除配置「{}」吗？", trim(&p.name, 32)),
            detail: "点击「保存并启用」后，配置变更才会生效。",
            target: Target::Profile(p.id.clone()),
        }
    }
    pub(super) fn template(t: &PromptTemplate) -> Self {
        Self {
            title: "删除提示词模板",
            question: format!("确定删除模板「{}」吗？", trim(&t.name, 32)),
            detail: "模板将从提示词库移除，已填入的提示词不受影响。",
            target: Target::Template(t.id.clone()),
        }
    }

    // Intentionally ignore ModalResponse::should_close: neither backdrop nor Esc is a choice.
    fn buttons(&self, ctx: &Context, dark: bool) -> (Response, Response) {
        let (_, paper, border, muted, ink) = palette(dark);
        let (id, action, fill) = match &self.target {
            Target::Queue { action, .. } => ("queue-confirm", *action, BLUE),
            _ => ("delete-confirm", "确定", RED),
        };
        let queue = matches!(self.target, Target::Queue { .. });
        let accent = if queue && dark {
            Color32::from_rgb(146, 162, 255)
        } else if queue {
            BLUE
        } else if dark {
            Color32::from_rgb(255, 145, 142)
        } else {
            RED
        };
        Modal::new(Id::new(id))
            .backdrop_color(Color32::from_black_alpha(if dark { 135 } else { 85 }))
            .frame(
                Frame::window(&ctx.style())
                    .fill(paper)
                    .stroke(Stroke::new(1.0_f32, border))
                    .inner_margin(22)
                    .corner_radius(16),
            )
            .show(ctx, |ui| {
                ui.set_width(380.);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
                    let c = r.center();
                    let p = ui.painter();
                    p.rect_filled(r, 9, accent.gamma_multiply(0.14));
                    let stroke = Stroke::new(1.6_f32, accent);
                    if queue {
                        for y in [-5., 0., 5.] {
                            p.circle_filled(c + vec2(-7., y), 1.2, accent);
                            p.line_segment([c + vec2(-3., y), c + vec2(7., y)], stroke);
                        }
                    } else {
                        p.rect_stroke(
                            Rect::from_center_size(c + vec2(0., 2.), vec2(12., 12.)),
                            2,
                            stroke,
                            StrokeKind::Inside,
                        );
                        for (y, w) in [(-5., 8.), (-8., 3.)] {
                            p.line_segment([c + vec2(-w, y), c + vec2(w, y)], stroke);
                        }
                        for x in [-2., 2.] {
                            p.line_segment([c + vec2(x, -1.), c + vec2(x, 5.)], stroke);
                        }
                    }
                    ui.label(RichText::new(self.title).color(ink).size(19.).strong());
                });
                ui.add_space(5.);
                ui.label(RichText::new(&self.question).color(ink).size(15.));
                ui.label(RichText::new(self.detail).color(muted).size(13.));
                ui.add_space(10.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = ui.add_sized(
                        [86., 34.],
                        Button::new(RichText::new(action).color(Color32::WHITE).strong())
                            .fill(fill)
                            .corner_radius(8),
                    );
                    let cancel = ui.add_sized([86., 34.], Button::new("取消").corner_radius(8));
                    (ok, cancel)
                })
                .inner
            })
            .inner
    }
}

impl App {
    pub(super) fn show_confirm_dialog(&mut self, ctx: &Context) {
        let Some(request) = &self.confirm_dialog else {
            return;
        };
        let (ok, cancel) = request.buttons(ctx, self.cfg.dark);
        if ok.clicked() || cancel.clicked() {
            let request = self.confirm_dialog.take().unwrap();
            if ok.clicked() {
                self.apply_confirmation(request);
            }
            ctx.request_repaint();
        }
    }
    pub(crate) fn apply_confirmation(&mut self, request: ConfirmRequest) {
        match request.target {
            Target::Queue {
                tasks,
                profile,
                endpoint,
                model,
                ..
            } => {
                if get_active_profile(&self.api).is_some_and(|p| {
                    p.id == profile
                        && p.endpoint == endpoint
                        && p.model == model
                        && !p.api_key.trim().is_empty()
                }) {
                    self.commit_queue(tasks);
                } else {
                    self.status = "API 配置已变化，请重新确认".into();
                }
            }
            Target::Tasks(ids) => {
                let n = remove_tasks(&mut self.st.tasks, &ids);
                if n > 0 {
                    self.dirty();
                }
                self.status = format!("已从工作区删除 {n} 个任务");
            }
            Target::History { task, index, id } => {
                let Some(t) = self.st.tasks.iter_mut().find(|t| t.id == task && idle(t)) else {
                    return;
                };
                if !t.history.get(index).is_some_and(|h| h.id == id) {
                    return;
                }
                let version = t.history.remove(index).version;
                t.active_index = t.history.len() as i32 - 1;
                if t.history.is_empty() {
                    t.compare_mode = false;
                    t.state = "idle".into();
                }
                self.status = format!("已删除历史版本 V{version}");
                self.dirty();
            }
            Target::Profile(id) => {
                if !self.can_edit_api()
                    || !self
                        .draft
                        .profiles
                        .get(self.selected)
                        .is_some_and(|a| a.id == id)
                {
                    return;
                }
                self.draft.profiles.remove(self.selected);
                self.selected = 0;
                if self.draft.profiles.is_empty() {
                    self.draft = sanitize_profiles(&json!([{"name":"新配置"}]), None);
                }
            }
            Target::Template(id) => {
                let mut list = self.templates.clone();
                list.retain(|t| t.id != id);
                self.save_templates(list);
            }
        }
    }
}
