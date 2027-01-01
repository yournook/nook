//! The fonts that come with the app. Characters that they lack, such as Japanese, come from the system.

use std::borrow::Cow;

use gpui::{App, Font, FontFallbacks, FontWeight, font};

pub const SANS: &str = "Momo Trust Sans";
pub const MONO: &str = "JetBrains Mono";
/// Behind both of them, with the weights 400 and 700. The system looks for a font behind another one
/// only among those that it knows, so this one is in the bundle of the app, whose `Info.plist` tells
/// the system about it, and not in the program. Without the bundle, the next one takes its place.
pub const JAPANESE: &str = "LINE Seed JP";
/// Only for the name in the logo.
pub const DISPLAY: &str = "Momo Trust Display";

pub fn load(cx: &App) -> anyhow::Result<()> {
    macro_rules! files {
        ($($name:literal),* $(,)?) => {
            vec![$(Cow::Borrowed(
                include_bytes!(concat!("../../assets/fonts/", $name, ".ttf")).as_slice(),
            )),*]
        };
    }
    cx.text_system().add_fonts(files![
        "JetBrainsMono-Regular",
        "JetBrainsMono-Medium",
        "JetBrainsMono-Bold",
        "JetBrainsMono-ExtraBold",
        "MomoTrustDisplay-Regular",
        "MomoTrustSans-Regular",
        "MomoTrustSans-Medium",
        "MomoTrustSans-SemiBold",
        "MomoTrustSans-Bold",
    ])
}

#[must_use]
pub fn sans(weight: FontWeight) -> Font {
    with_fallbacks(SANS, weight, &[JAPANESE, "Hiragino Sans"])
}

/// Without ligatures, so that `->` stays two characters.
#[must_use]
pub fn mono(weight: FontWeight) -> Font {
    let mut mono = with_fallbacks(MONO, weight, &["Menlo", JAPANESE, "Hiragino Sans"]);
    mono.features = gpui::FontFeatures::disable_ligatures();
    mono
}

fn with_fallbacks(family: &'static str, weight: FontWeight, others: &[&str]) -> Font {
    let mut font = font(family);
    font.weight = weight;
    font.fallbacks = Some(FontFallbacks::from_fonts(
        others.iter().map(ToString::to_string).collect(),
    ));
    font
}
