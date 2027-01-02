//! The mark of a state. Its color never says anything that the mark does not say too.

use std::cell::Cell;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Entity, FontWeight, Global, Hsla, Pixels, RenderOnce, Task,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use nook_app_model::card::{Mark, Tone};
use nook_app_model::nook_client::ui_settings::Setting;

use super::fonts;
use super::theme::Theme;
use crate::settings::is_on;

impl Theme {
    #[must_use]
    pub fn of_tone(&self, tone: Tone) -> Hsla {
        match tone {
            Tone::Quiet => self.dim,
            Tone::Waits => self.yellow,
            Tone::Stopped => self.red,
            Tone::Done => self.green,
            Tone::Works => self.blue,
            Tone::Checks => self.cyan,
            Tone::Talks => self.mauve,
        }
    }
}

/// The dots of the ten marks that turn, as in the characters `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`: the lowest three bits
/// are the left column from the top, and the next three the right one.
const TURNS: [u8; 10] = [
    0b00_1011, 0b01_1001, 0b11_1001, 0b11_1000, 0b11_1100, 0b11_0100, 0b10_0110, 0b10_0111,
    0b00_0111, 0b00_1111,
];
const STEP: Duration = Duration::from_millis(100);

/// Everything turns at the same time, and nothing is drawn again if nothing turns.
#[derive(Default)]
struct Pulse {
    step: usize,
    is_read: Cell<bool>,
    beats: Option<Task<()>>,
}

struct ThePulse(Entity<Pulse>);

/// As the person wants it, here or for the whole system.
fn stands_still(cx: &App) -> bool {
    cx.reduce_motion() || !is_on(Setting::Motion, cx)
}

impl Global for ThePulse {}

impl Pulse {
    fn step(cx: &mut App) -> usize {
        if !cx.has_global::<ThePulse>() {
            let pulse = cx.new(|_| Self::default());
            cx.set_global(ThePulse(pulse));
        }
        let pulse = cx.global::<ThePulse>().0.clone();
        let now = pulse.read(cx);
        now.is_read.set(true);
        let (step, stands) = (now.step, now.beats.is_none());
        if stands {
            // Not while the window is being drawn.
            cx.defer(move |cx| pulse.update(cx, Pulse::beat));
        }
        step
    }

    fn beat(&mut self, cx: &mut gpui::Context<Self>) {
        if self.beats.is_some() {
            return;
        }
        self.beats = Some(cx.spawn(async move |pulse, cx| {
            loop {
                cx.background_executor().timer(STEP).await;
                let goes_on = pulse.update(cx, |pulse, cx| {
                    if !pulse.is_read.replace(false) {
                        pulse.beats = None;
                        return false;
                    }
                    pulse.step = (pulse.step + 1) % TURNS.len();
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }
}

#[derive(IntoElement)]
pub struct Sign {
    mark: Mark,
    color: Hsla,
    size: Pixels,
}

/// As wide as a character of the monospaced font.
#[must_use]
pub fn sign(mark: Mark, color: Hsla, size: Pixels) -> Sign {
    Sign { mark, color, size }
}

impl RenderOnce for Sign {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (color, height) = (self.color, self.size);
        let place = div()
            .flex_none()
            .w(height * 0.6)
            .h(height * 1.3)
            .flex()
            .items_center();
        if self.mark == Mark::Turns && !stands_still(cx) {
            let dots = TURNS[Pulse::step(cx)];
            let drawn = canvas(
                |_, _, _| {},
                move |bounds, (), window, _| paint_dots(bounds, dots, color, height, window),
            );
            return place.child(drawn.size_full());
        }
        let weight = match self.mark {
            Mark::Asks | Mark::Bad | Mark::Broken => FontWeight::EXTRA_BOLD,
            _ => FontWeight::BOLD,
        };
        place
            .font(fonts::mono(weight))
            .text_size(height)
            .line_height(height * 1.3)
            .text_color(color)
            .child(self.mark.symbol())
    }
}

fn paint_dots(bounds: Bounds<Pixels>, dots: u8, color: Hsla, height: Pixels, window: &mut Window) {
    let (dot, gap) = (height * 0.2, height * 0.3);
    let top = bounds.top() + (bounds.size.height - dot - gap * 2.) / 2.;
    for at in (0..6_u8).filter(|at| dots & (1 << at) != 0) {
        let (column, row) = (f32::from(at / 3), f32::from(at % 3));
        let place = point(bounds.left() + gap * column, top + gap * row);
        let dot = Bounds::new(place, size(dot, dot));
        window.paint_quad(fill(dot, color).corner_radii(height * 0.1));
    }
}

/// A small dot, such as the one in front of a reason that was not seen.
#[must_use]
pub fn dot(color: Hsla, is_hollow: bool) -> gpui::Div {
    let dot = div().flex_none().size(px(7.)).rounded_full();
    if is_hollow {
        dot.border(px(1.5)).border_color(color)
    } else {
        dot.bg(color)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use nook_app_model::nook_protocol::task::TaskState;

    use super::{STEP, ThePulse};
    use crate::fake::{Fake, window};
    use crate::settings::tests::with_file;

    #[gpui::test]
    fn the_mark_of_what_works_turns_only_if_the_person_wants_it(cx: &mut TestAppContext) {
        let fake = Fake::new();
        fake.state().phase = TaskState::Running;
        let (_shell, _files, cx) = window(&fake, cx);
        let turns = |cx: &mut VisualTestContext| {
            let step = |cx: &mut VisualTestContext| {
                cx.update(|_, cx| cx.global::<ThePulse>().0.read(cx).step)
            };
            // What was drawn before it had to stop goes on for one more.
            for _ in 0..2 {
                cx.executor().advance_clock(STEP);
                cx.run_until_parked();
            }
            let before = step(cx);
            cx.executor().advance_clock(STEP);
            cx.run_until_parked();
            step(cx) != before
        };
        assert!(turns(cx));
        let _home = with_file("[screen]\nmotion = false\n", cx);
        assert!(!turns(cx));
    }
}
