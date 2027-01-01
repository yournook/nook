//! The colours, by day and by night.

use gpui::{App, Global, Hsla, WindowAppearance, rgb};

#[derive(Clone, Debug)]
pub struct Theme {
    pub is_dark: bool,
    pub ground: Hsla,
    pub panel: Hsla,
    pub surface: Hsla,
    pub code: Hsla,
    /// What a card, a pane, and a field are made of.
    pub card: Hsla,
    pub card_hover: Hsla,
    pub line: Hsla,
    pub rail: Hsla,
    pub pick: Hsla,
    pub chosen: Hsla,
    pub frame: Hsla,
    pub dash: Hsla,
    /// From the strongest text to the weakest.
    pub ink: Hsla,
    pub body: Hsla,
    pub muted: Hsla,
    pub dim: Hsla,
    pub yellow: Hsla,
    pub yellow_line: Hsla,
    pub red: Hsla,
    pub green: Hsla,
    pub blue: Hsla,
    pub cyan: Hsla,
    pub mauve: Hsla,
    /// The button that stands out.
    pub lamp: Hsla,
    pub lamp_ink: Hsla,
    pub on_red: Hsla,
    pub added: Hsla,
    pub removed: Hsla,
    pub added_word: Hsla,
    pub removed_word: Hsla,
    pub marked: Hsla,
    pub veil: Hsla,
    pub selection: Hsla,
}

impl Global for Theme {}

impl Theme {
    #[must_use]
    pub fn light() -> Self {
        Self {
            is_dark: false,
            ground: color(0x00ff_ffff, 1.0),
            panel: color(0x00ff_ffff, 1.0),
            surface: color(0x00f3_f3f3, 1.0),
            code: color(0x00ff_ffff, 1.0),
            card: color(0x00f5_f5f5, 1.0),
            card_hover: color(0x00eb_ebeb, 1.0),
            line: color(0x00dc_dcdc, 1.0),
            rail: color(0x00f2_f2f2, 1.0),
            pick: color(0x00ff_ffff, 1.0),
            chosen: color(0x00de_dede, 1.0),
            frame: color(0x00cf_cfcf, 1.0),
            dash: color(0x00b5_b5b5, 1.0),
            ink: color(0x0011_1111, 1.0),
            body: color(0x0033_3333, 1.0),
            muted: color(0x0055_5555, 1.0),
            dim: color(0x0060_6060, 1.0),
            yellow: color(0x00a8_5200, 1.0),
            yellow_line: color(0x00ff_b300, 1.0),
            red: color(0x00c4_281c, 1.0),
            green: color(0x001c_7337, 1.0),
            blue: color(0x001f_5fbf, 1.0),
            cyan: color(0x000b_6e78, 1.0),
            mauve: color(0x007a_3f9d, 1.0),
            lamp: color(0x00ff_c21a, 1.0),
            lamp_ink: color(0x0011_1111, 1.0),
            on_red: color(0x00ff_ffff, 1.0),
            added: color(0x001e_a046, 0.1),
            removed: color(0x00dc_281e, 0.08),
            added_word: color(0x001e_a046, 0.26),
            removed_word: color(0x00dc_281e, 0.19),
            marked: color(0x00ff_e100, 0.34),
            veil: color(0x0000_0000, 0.22),
            selection: color(0x00ff_c21a, 0.38),
        }
    }

    #[must_use]
    pub fn dark() -> Self {
        Self {
            is_dark: true,
            ground: color(0x0003_0303, 1.0),
            panel: color(0x0008_0808, 1.0),
            surface: color(0x001a_1a1a, 1.0),
            code: color(0x0003_0303, 1.0),
            card: color(0x0012_1212, 1.0),
            card_hover: color(0x001d_1d1d, 1.0),
            line: color(0x0033_3333, 1.0),
            rail: color(0x000f_0f0f, 1.0),
            pick: color(0x0029_2929, 1.0),
            chosen: color(0x002c_2c2c, 1.0),
            frame: color(0x003a_3a3a, 1.0),
            dash: color(0x0050_5050, 1.0),
            ink: color(0x00f5_f5f5, 1.0),
            body: color(0x00d2_d2d2, 1.0),
            muted: color(0x00b8_b8b8, 1.0),
            dim: color(0x008f_8f8f, 1.0),
            yellow: color(0x00ff_c940, 1.0),
            yellow_line: color(0x00ff_c21a, 1.0),
            red: color(0x00ff_7a6b, 1.0),
            green: color(0x006f_ce8a, 1.0),
            blue: color(0x0086_b4ff, 1.0),
            cyan: color(0x0063_cbd6, 1.0),
            mauve: color(0x00cf_9cf0, 1.0),
            lamp: color(0x00ff_c21a, 1.0),
            lamp_ink: color(0x0011_1111, 1.0),
            on_red: color(0x0011_1111, 1.0),
            added: color(0x003c_c86e, 0.1),
            removed: color(0x00ff_5a4b, 0.11),
            added_word: color(0x003c_c86e, 0.26),
            removed_word: color(0x00ff_5a4b, 0.26),
            marked: color(0x00ff_c800, 0.16),
            veil: color(0x0000_0000, 0.68),
            selection: color(0x00ff_c21a, 0.38),
        }
    }

    #[must_use]
    pub fn of(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

fn color(hex: u32, opacity: f32) -> Hsla {
    Hsla::from(rgb(hex)).opacity(opacity)
}
