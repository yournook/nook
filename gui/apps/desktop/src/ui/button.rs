//! One form for every button. Only the one that goes on is filled, and only what throws work away or
//! stops it is red.

use gpui::{
    App, BoxShadow, ClickEvent, ElementId, FocusHandle, FontWeight, Pixels, Point, RenderOnce,
    SharedString, TextRun, Window, div, prelude::*, px,
};

use super::fonts;
use super::theme::{ActiveTheme as _, Theme};

const SIZE: Pixels = px(13.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    /// Words alone.
    Quiet,
    Usual,
    Main,
    Harsh,
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    after: Option<SharedString>,
    weight: Weight,
    height: Pixels,
    is_disabled: bool,
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
}

#[must_use]
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button {
        id: id.into(),
        label: label.into(),
        after: None,
        weight: Weight::Usual,
        height: px(34.),
        is_disabled: false,
        focus: None,
        on_click: None,
    }
}

impl Button {
    /// The one that stands out. At most one of a window is.
    #[must_use]
    pub fn main(mut self, is_main: bool) -> Self {
        if is_main {
            self.weight = Weight::Main;
        }
        self
    }

    #[must_use]
    pub fn harsh(mut self, is_harsh: bool) -> Self {
        if is_harsh {
            self.weight = Weight::Harsh;
        }
        self
    }

    #[must_use]
    pub fn quiet(mut self) -> Self {
        self.weight = Weight::Quiet;
        self
    }

    #[must_use]
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    /// A few weaker words behind the label.
    #[must_use]
    pub fn after(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.after = text.map(Into::into);
        self
    }

    #[must_use]
    pub fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self
    }

    /// Has a ring while it has the keys.
    #[must_use]
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    #[must_use]
    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }
}

/// Around what has the keys.
fn rings(theme: &Theme) -> Vec<BoxShadow> {
    let ring = |color, width| BoxShadow {
        color,
        offset: Point::default(),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset: false,
    };
    vec![ring(theme.blue, 4.), ring(theme.panel, 2.)]
}

/// Of a quiet button with this label.
#[must_use]
pub fn width_of(label: &'static str, window: &Window) -> Pixels {
    let run = TextRun {
        len: label.len(),
        font: fonts::sans(FontWeight::NORMAL),
        color: gpui::transparent_black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = window.text_system();
    text.shape_line(label.into(), SIZE, &[run], None).width()
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ground, hovered, ink) = match self.weight {
            Weight::Quiet => (None, None, theme.muted),
            Weight::Usual => (Some(theme.card_hover), Some(theme.chosen), theme.ink),
            Weight::Main => (Some(theme.ink), Some(theme.ink.opacity(0.84)), theme.panel),
            Weight::Harsh => (Some(theme.red), Some(theme.red.opacity(0.88)), theme.on_red),
        };
        let strong = theme.ink;
        let is_quiet = self.weight == Weight::Quiet;
        let rings = rings(theme);
        div()
            .id(self.id)
            .role(gpui::Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(self.height)
            .when(!is_quiet, |it| it.px(px(14.)).rounded(px(8.)))
            .when_some(ground, Styled::bg)
            .font(fonts::sans(if is_quiet {
                FontWeight::NORMAL
            } else {
                FontWeight::MEDIUM
            }))
            .text_size(SIZE)
            .text_color(ink)
            .whitespace_nowrap()
            .when_some(self.focus, |it, focus| {
                it.track_focus(&focus).focus(move |it| it.shadow(rings))
            })
            .child(self.label)
            .children(self.after.map(|text| {
                div()
                    .font(fonts::mono(FontWeight::NORMAL))
                    .text_size(px(11.5))
                    .opacity(0.7)
                    .child(text)
            }))
            .map(|it| {
                if self.is_disabled {
                    return it.opacity(0.45);
                }
                it.cursor_pointer()
                    .hover(move |style| match hovered {
                        Some(color) => style.bg(color),
                        None => style.text_color(strong),
                    })
                    .when_some(self.on_click, |it, on_click| it.on_click(on_click))
            })
    }
}

type OnChoose = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A few words beside each other, of which one is chosen.
#[derive(IntoElement)]
pub struct Switch {
    id: &'static str,
    names: Vec<SharedString>,
    chosen: usize,
    /// One for each of them, if the keys can go there.
    focus: Vec<FocusHandle>,
    on_choose: OnChoose,
}

impl Switch {
    /// Has a ring around the one that has the keys.
    #[must_use]
    pub fn focus(mut self, focus: &[FocusHandle]) -> Self {
        self.focus = focus.to_vec();
        self
    }
}

#[must_use]
pub fn switch(
    id: &'static str,
    names: impl IntoIterator<Item = impl Into<SharedString>>,
    chosen: usize,
    on_choose: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Switch {
    Switch {
        id,
        names: names.into_iter().map(Into::into).collect(),
        chosen,
        focus: Vec::new(),
        on_choose: std::rc::Rc::new(on_choose),
    }
}

impl RenderOnce for Switch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (ink, muted, ground) = (theme.ink, theme.muted, theme.card_hover);
        let rings = rings(theme);
        let names = self.names.into_iter().enumerate().map(move |(at, name)| {
            let is_chosen = at == self.chosen;
            let on_choose = std::rc::Rc::clone(&self.on_choose);
            div()
                .id((self.id, at))
                .role(gpui::Role::Tab)
                .aria_label(name.clone())
                .px(px(9.))
                .h(px(21.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .font(fonts::sans(FontWeight::MEDIUM))
                .text_size(px(11.5))
                .text_color(if is_chosen { ink } else { muted })
                .when(is_chosen, |it| it.bg(ground))
                .when_some(self.focus.get(at).cloned(), |it, focus| {
                    let rings = rings.clone();
                    it.track_focus(&focus).focus(move |it| it.shadow(rings))
                })
                .when(!is_chosen, |it| {
                    it.cursor_pointer()
                        .hover(move |style| style.text_color(ink))
                })
                .child(name)
                .on_click(move |_, window, cx| on_choose(at, window, cx))
        });
        div().flex().flex_none().gap(px(2.)).children(names)
    }
}
