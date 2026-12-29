use super::{Context, Panel, RawInput};
use eframe::egui;
use eframe::egui::{Event, MouseWheelUnit};

#[derive(Default)]
pub(crate) struct Wheel {
    target: (Option<Panel>, usize),
    remaining: f32,
    velocity: f32,
    starting: bool,
}

impl Wheel {
    pub(super) fn moving(&self) -> bool {
        self.remaining != 0.
    }

    pub(super) fn capture(&mut self, raw: &mut RawInput, target: (Option<Panel>, usize)) {
        if self.target != target {
            *self = Self {
                target,
                ..Default::default()
            };
        }
        raw.events.retain(|event| {
            match event {
                Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta,
                    modifiers,
                } if modifiers.is_none() && delta.x == 0. && delta.y != 0. => {
                    if self.remaining * delta.y < 0. {
                        self.remaining = 0.;
                        self.velocity = 0.;
                    }
                    self.starting |= !self.moving();
                    self.remaining += delta.y;
                    return false;
                }
                Event::MouseWheel { .. }
                | Event::PointerGone
                | Event::PointerButton { pressed: true, .. } => {
                    self.remaining = 0.;
                    self.velocity = 0.;
                }
                _ => {}
            }
            true
        });
    }

    fn advance(&mut self, dt: f32) -> f32 {
        // Exact critically damped spring in lines. New ticks move the destination
        // without restarting the velocity curve. Limit jumps after a slow frame.
        let dt = dt.clamp(0., 0.032);
        let omega = 22.0;
        let decay = (-omega * dt).exp();
        let old = self.remaining;
        let slope = omega * old - self.velocity;
        self.remaining = (old + slope * dt) * decay;
        self.velocity = (self.velocity + omega * slope * dt) * decay;
        if self.remaining.abs() < 0.006 {
            self.remaining = 0.;
            self.velocity = 0.;
        }
        old - self.remaining
    }

    pub(super) fn apply(&mut self, ctx: &Context) {
        if ctx.current_pass_index() != 0 {
            return;
        }
        let moving = self.moving();
        ctx.data_mut(|d| {
            if !moving || self.starting {
                d.remove::<egui::Id>(egui::Id::new("wheel-origin"));
            }
            d.insert_temp(egui::Id::new("wheel-active"), moving);
        });
        self.starting = false;
        if !moving {
            return;
        }
        let speed = ctx.options(|o| o.input_options.line_scroll_speed);
        ctx.input_mut(|i| i.smooth_scroll_delta.y += speed * self.advance(i.stable_dt));
        ctx.request_repaint();
    }
}

// Only the prompt under the cursor at gesture start may take wheel input.
// A prompt passing beneath a stationary pointer must not interrupt the list.
pub(super) fn prompt_multiplier(ui: &egui::Ui, key: egui::Id, rect: egui::Rect) -> f32 {
    let hovered = ui.rect_contains_pointer(rect);
    ui.ctx().data_mut(|d| {
        if !d
            .get_temp::<bool>(egui::Id::new("wheel-active"))
            .unwrap_or(false)
        {
            return 1.;
        }
        let origin = egui::Id::new("wheel-origin");
        if hovered && d.get_temp::<egui::Id>(origin).is_none() {
            d.insert_temp(origin, key);
        }
        if d.get_temp::<egui::Id>(origin) == Some(key) {
            1.
        } else {
            0.
        }
    })
}

pub(super) fn finish_frame(ctx: &Context) {
    ctx.data_mut(|d| {
        if d.get_temp::<bool>(egui::Id::new("wheel-active")) == Some(true) {
            d.get_temp_mut_or_insert_with(egui::Id::new("wheel-origin"), || egui::Id::NULL);
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{vec2, Modifiers};

    #[test]
    fn wheel_distance_and_reversal() {
        for fps in [30., 60., 144.] {
            let mut wheel = Wheel::default();
            let mut raw = RawInput::default();
            let tick = |y| Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., y),
                modifiers: Modifiers::NONE,
            };
            raw.events.push(tick(-1.));
            wheel.capture(&mut raw, (None, 0));
            assert!(raw.events.is_empty());
            assert!(wheel.advance(1. / fps) < 0.);
            raw.events.extend([tick(1.), tick(1.)]);
            wheel.capture(&mut raw, (None, 0));
            let mut total = 0.;
            for _ in 0..60 {
                let step = wheel.advance(1. / fps);
                assert!((0.0..0.6).contains(&step));
                total += step;
            }
            assert!((total - 2.).abs() < 1e-5);
            assert!(!wheel.moving());
        }
    }
    #[test]
    fn spaced_ticks_keep_moving_without_losing_distance() {
        let mut wheel = Wheel::default();
        let mut total = 0.;
        for frame in 0..150 {
            if frame < 100 && frame % 10 == 0 {
                let mut raw = RawInput::default();
                raw.events.push(Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: vec2(0., -1.),
                    modifiers: Modifiers::NONE,
                });
                let velocity = wheel.velocity;
                wheel.capture(&mut raw, (None, 0));
                assert_eq!(wheel.velocity, velocity);
            }
            let dy = wheel.advance(1. / 60.);
            if frame < 100 {
                assert!(dy < -0.02);
            }
            total += dy;
        }
        assert!((total + 10.).abs() < 1e-4 && !wheel.moving());
    }
}
