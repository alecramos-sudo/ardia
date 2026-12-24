//! Color emoji fonts as user font fallbacks.
//!
//! `load_family` skips any face without an 'm' glyph, so that it never
//! becomes a primary font whose em metrics are measured. Emoji fonts have no
//! 'm', so a family like "Noto Color Emoji" could not be loaded, and an app
//! couldn't name it in `FontFallbacks`. cosmic-text's own fallback then often
//! picks a monochrome symbols font first ("Noto Sans Symbols2"), and emoji
//! such as 📚 and 🎮 render in black and white. Known emoji fonts are let
//! through, the way the macOS text system loads Apple Color Emoji.

/// Whether a face without an 'm' glyph may still be loaded by family name.
pub(crate) fn may_load_without_m(postscript_name: &str) -> bool {
    crate::cosmic_text_system::check_is_known_emoji_font(postscript_name)
}

pub(crate) const COLOR_EMOJI_FAMILY: &str = "Noto Color Emoji";

pub(crate) fn wants_color(grapheme: &str) -> bool {
    if grapheme.is_ascii() || grapheme.contains('\u{FE0E}') {
        return false;
    }
    grapheme.contains('\u{FE0F}')
        || grapheme.chars().any(|c| {
            matches!(c as u32, 0x231A..=0x2B55 | 0x1F004..) && gpui::is_emoji_presentation(c)
        })
}

#[cfg(test)]
mod tests {
    use super::wants_color;

    #[test]
    fn every_emoji_presentation_char_passes_the_range_prefilter() {
        for base in (0..=0x10FFFF_u32).filter_map(char::from_u32) {
            if gpui::is_emoji_presentation(base) {
                assert!(wants_color(&base.to_string()), "U+{:04X}", base as u32);
            }
        }
    }

    #[test]
    fn emoji_presentation_graphemes_want_color_and_text_ones_do_not() {
        for grapheme in [
            "😀",
            "🥰",
            "🇺🇸",
            "❤️",
            "☺️",
            "1️⃣",
            "👩\u{200D}👧",
            "👍🏽",
            "☝🏽",
        ] {
            assert!(wants_color(grapheme), "{grapheme:?}");
        }
        for grapheme in ["a", "1", "#", "©", "❤", "↩", "字", "é", "😀\u{FE0E}"] {
            assert!(!wants_color(grapheme), "{grapheme:?}");
        }
    }
}
