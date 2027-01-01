//! Shows how much there is, and where its important lines are.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, ElementId, Hitbox, HitboxBehavior, Hsla, IntoElement, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Window, canvas, div,
    fill, point, prelude::*, px, size,
};

use super::theme::ActiveTheme as _;

const WIDTH: Pixels = px(12.);
const SHORTEST: Pixels = px(28.);

/// A line that stands out, from 0 at the top to 1 at the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    pub at: f32,
    pub color: Hsla,
}

pub trait Scrolls: Clone + 'static {
    /// How far it is scrolled, and how far it can be.
    fn scrolled(&self) -> (Pixels, Pixels);
    fn height(&self) -> Pixels;
    fn scroll_to(&self, top: Pixels);
    fn drag_started(&self) {}
    fn drag_ended(&self) {}
}

impl Scrolls for ListState {
    fn scrolled(&self) -> (Pixels, Pixels) {
        (
            -self.scroll_px_offset_for_scrollbar().y,
            self.max_offset_for_scrollbar().y,
        )
    }

    fn height(&self) -> Pixels {
        self.viewport_bounds().size.height
    }

    fn scroll_to(&self, top: Pixels) {
        self.set_offset_from_scrollbar(point(px(0.), -top));
    }

    fn drag_started(&self) {
        self.scrollbar_drag_started();
    }

    fn drag_ended(&self) {
        self.scrollbar_drag_ended();
    }
}

impl Scrolls for ScrollHandle {
    fn scrolled(&self) -> (Pixels, Pixels) {
        (-self.offset().y, self.max_offset().y)
    }

    fn height(&self) -> Pixels {
        self.bounds().size.height
    }

    fn scroll_to(&self, top: Pixels) {
        self.set_offset(Point {
            y: -top,
            ..self.offset()
        });
    }
}

struct Thumb {
    bounds: Bounds<Pixels>,
    /// How far the content goes for each pixel of the thumb.
    ratio: f32,
}

fn thumb(track: Bounds<Pixels>, scrolls: &impl Scrolls) -> Option<Thumb> {
    let (top, most) = scrolls.scrolled();
    let visible = scrolls.height();
    if most <= px(0.5) || visible <= px(0.) {
        return None;
    }
    let length = (track.size.height * (visible / (visible + most))).max(SHORTEST);
    let way = (track.size.height - length).max(px(1.));
    let y = track.top() + way * (top / most).clamp(0., 1.);
    Some(Thumb {
        bounds: Bounds::new(
            point(track.right() - px(8.), y + px(2.)),
            size(px(5.), length - px(4.)),
        ),
        ratio: most / way,
    })
}

/// Stands at the right edge of the nearest element with a position.
pub fn scrollbar(
    id: impl Into<ElementId>,
    scrolls: &impl Scrolls,
    ticks: Rc<[Tick]>,
) -> impl IntoElement {
    let id = id.into();
    let scrolls = scrolls.clone();
    let track = canvas(
        |track, window, _| window.insert_hitbox(track, HitboxBehavior::Normal),
        move |track, hitbox, window, cx| {
            // Where the mouse holds the thumb.
            let held = window.use_keyed_state(id, cx, |_, _| Rc::new(Cell::new(None::<Pixels>)));
            let held = Rc::clone(held.read(cx));
            paint(track, &scrolls, &ticks, &held, window, cx);
            listen(&hitbox, &scrolls, &held, window);
        },
    );
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(WIDTH)
        .child(track.size_full())
}

fn paint(
    track: Bounds<Pixels>,
    scrolls: &impl Scrolls,
    ticks: &[Tick],
    held: &Cell<Option<Pixels>>,
    window: &mut Window,
    cx: &App,
) {
    let Some(thumb) = thumb(track, scrolls) else {
        return;
    };
    for tick in ticks {
        let y = track.top() + track.size.height * tick.at;
        let at = Bounds::new(point(track.right() - px(3.), y), size(px(3.), px(2.)));
        window.paint_quad(fill(at, tick.color));
    }
    let theme = cx.theme();
    let color = if held.get().is_some() {
        theme.dash
    } else {
        theme.line
    };
    window.paint_quad(fill(thumb.bounds, color).corner_radii(px(2.5)));
}

fn listen(
    hitbox: &Hitbox,
    scrolls: &impl Scrolls,
    held: &Rc<Cell<Option<Pixels>>>,
    window: &mut Window,
) {
    let track = hitbox.bounds;
    window.on_mouse_event({
        let (scrolls, held) = (scrolls.clone(), Rc::clone(held));
        let hitbox = hitbox.clone();
        move |event: &MouseDownEvent, phase, window, cx| {
            let is_here = hitbox.is_hovered(window) && event.button == MouseButton::Left;
            let Some(thumb) = thumb(track, &scrolls).filter(|_| phase.capture() && is_here) else {
                return;
            };
            cx.stop_propagation();
            let mut within = event.position.y - thumb.bounds.top();
            if within < px(0.) || within > thumb.bounds.size.height {
                within = thumb.bounds.size.height / 2.;
            }
            scrolls.drag_started();
            held.set(Some(within));
            drag(track, &scrolls, event.position.y - within);
            window.refresh();
        }
    });
    if held.get().is_none() {
        return;
    }
    window.on_mouse_event({
        let (scrolls, held) = (scrolls.clone(), Rc::clone(held));
        move |event: &MouseMoveEvent, phase, window, cx| {
            if let Some(hold) = held.get().filter(|_| phase.capture()) {
                cx.stop_propagation();
                drag(track, &scrolls, event.position.y - hold);
                window.refresh();
            }
        }
    });
    window.on_mouse_event({
        let (scrolls, held) = (scrolls.clone(), Rc::clone(held));
        move |_: &MouseUpEvent, phase, window, _| {
            if phase.capture() && held.take().is_some() {
                scrolls.drag_ended();
                window.refresh();
            }
        }
    });
}

fn drag(track: Bounds<Pixels>, scrolls: &impl Scrolls, to: Pixels) {
    if let Some(thumb) = thumb(track, scrolls) {
        let (_, most) = scrolls.scrolled();
        let top = (to - track.top() - px(2.)) * thumb.ratio;
        scrolls.scroll_to(top.clamp(px(0.), most));
    }
}
