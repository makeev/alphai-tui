//! The `default` preset on a light terminal.
//!
//! `Theme::DEFAULT` was drawn on black: its session bands are dark, its
//! cursor row and key plates are the terminal's colors inverted, and ANSI
//! yellow or cyan on white is a guess about somebody else's palette. Once
//! the terminal has said what its background is (`terminal::Colors`), the
//! same preset gets shades mixed from that background instead. The text and
//! the background stay the terminal's own, so the app still looks like the
//! window it runs in. On a dark terminal, or one that did not answer,
//! nothing changes.

use ratatui::style::Color;

use super::Theme;
use super::presets::mix;

/// The colors a terminal draws with when an app names none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Canvas {
    pub text: (u8, u8, u8),
    pub background: (u8, u8, u8),
    /// Whether it takes 24-bit colors; the 256 indexed ones always work.
    pub truecolor: bool,
}

impl Canvas {
    /// The canvas once the `[theme]` table has painted over it: shades mixed
    /// from the terminal's white would not show on somebody's own black.
    /// None for a background only the terminal knows the color of.
    pub(super) fn painted(self, background: Option<Color>, text: Option<Color>) -> Option<Self> {
        let background = match background {
            None | Some(Color::Reset) => self.background,
            Some(Color::Rgb(r, g, b)) => (r, g, b),
            Some(_) => return None,
        };
        let text = match text {
            Some(Color::Rgb(r, g, b)) => (r, g, b),
            _ => self.text,
        };
        Some(Self {
            text,
            background,
            ..self
        })
    }
}

/// The `default` preset on a terminal with these colors, if it told them.
pub(super) fn default_theme(canvas: Option<Canvas>) -> Theme {
    canvas.map_or(Theme::DEFAULT, on_canvas)
}

/// A background this bright is a light one: `#bcbcbc` and up.
const LIGHT: f64 = 0.5;

const GREEN: Color = Color::Rgb(0x1f, 0x88, 0x3d);
const RED: Color = Color::Rgb(0xcf, 0x22, 0x2e);
const AMBER: Color = Color::Rgb(0x9a, 0x67, 0x00);
const TEAL: Color = Color::Rgb(0x0e, 0x74, 0x90);
const VIOLET: Color = Color::Rgb(0x82, 0x50, 0xdf);

pub(super) fn on_canvas(canvas: Canvas) -> Theme {
    let rgb = |(r, g, b): (u8, u8, u8)| Color::Rgb(r, g, b);
    let (bg, text) = (rgb(canvas.background), rgb(canvas.text));
    if luminance(bg) < LIGHT {
        return Theme::DEFAULT;
    }
    if !canvas.truecolor {
        // The terminal's own sixteen, with what black assumed taken out.
        return Theme {
            flat: Color::DarkGray,
            pre_market_bg: Color::Indexed(230),
            post_market_bg: Color::Indexed(189),
            ..Theme::DEFAULT
        };
    }
    let subtle = tier(text, bg, 28, 4.5);
    Theme {
        accent: TEAL,
        accent_text: Color::Rgb(0xff, 0xff, 0xff),
        up: GREEN,
        down: RED,
        flat: subtle,
        pos: GREEN,
        neg: RED,
        error: RED,
        warn: AMBER,
        score_high: AMBER,
        sma_fast: AMBER,
        sma_slow: VIOLET,
        rsi_line: TEAL,
        ref_line: mix(bg, text, 40),
        pre_market_bg: mix(bg, Color::Rgb(0xd4, 0xa0, 0x17), 15),
        post_market_bg: mix(bg, Color::Rgb(0x4f, 0x62, 0xdd), 13),
        border: mix(bg, text, 28),
        subtle,
        faint: tier(text, bg, 44, 3.0),
        selection: mix(bg, TEAL, 15),
        surface: mix(bg, text, 4),
        ..Theme::DEFAULT
    }
}

/// `text` faded `pct` percent into the background, or less where that would
/// drop under `floor`: a low-contrast terminal theme has little to give.
fn tier(text: Color, bg: Color, pct: u16, floor: f64) -> Color {
    (0..=pct)
        .rev()
        .map(|pct| mix(text, bg, pct))
        .find(|shade| contrast(*shade, bg) >= floor)
        .unwrap_or(text)
}

/// WCAG relative luminance; a color that is not RGB has none to give.
pub(super) fn luminance(c: Color) -> f64 {
    let Color::Rgb(r, g, b) = c else {
        return 0.0;
    };
    let ch = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
}

/// WCAG contrast ratio of two sRGB colors.
pub(super) fn contrast(a: Color, b: Color) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::super::presets::tests::delta_e;
    use super::*;

    type Rgb = (u8, u8, u8);

    /// Light backgrounds people run: plain white, GitHub, Solarized,
    /// Gruvbox, Catppuccin Latte, and a gray one near the edge.
    const PAPERS: [(Rgb, Rgb); 6] = [
        ((0, 0, 0), (255, 255, 255)),
        ((0x24, 0x29, 0x2e), (0xff, 0xff, 0xff)),
        ((0x65, 0x7b, 0x83), (0xfd, 0xf6, 0xe3)),
        ((0x3c, 0x38, 0x36), (0xfb, 0xf1, 0xc7)),
        ((0x4c, 0x4f, 0x69), (0xef, 0xf1, 0xf5)),
        ((0x20, 0x20, 0x20), (0xe4, 0xe4, 0xe4)),
    ];

    fn canvas(text: Rgb, background: Rgb) -> Canvas {
        Canvas {
            text,
            background,
            truecolor: true,
        }
    }

    #[test]
    fn a_dark_terminal_keeps_the_look_it_had() {
        for background in [(0, 0, 0), (0x28, 0x2a, 0x36), (0x80, 0x80, 0x80)] {
            let t = on_canvas(canvas((255, 255, 255), background));
            assert_eq!(t, Theme::DEFAULT, "{background:?}");
        }
        // Nobody answered: the tests' own case, and an old terminal's.
        assert_eq!(default_theme(None), Theme::DEFAULT);
    }

    #[test]
    fn everything_reads_on_a_light_terminal() {
        for (text, background) in PAPERS {
            let t = on_canvas(canvas(text, background));
            let bg = Color::Rgb(background.0, background.1, background.2);
            // The window's own text and background stay the window's.
            assert_eq!((t.text, t.background), (Color::Reset, Color::Reset));
            for (slot, color) in [
                ("accent", t.accent),
                ("up", t.up),
                ("down", t.down),
                ("flat", t.flat),
                ("warn", t.warn),
                ("score_high", t.score_high),
                ("sma_slow", t.sma_slow),
                ("faint", t.faint),
            ] {
                let r = contrast(color, bg);
                assert!(r >= 3.0, "{slot} on {background:?} is {r:.2}");
                // Candles and marks are drawn over the session bands too.
                for band in [t.pre_market_bg, t.post_market_bg] {
                    let r = contrast(color, band);
                    assert!(r >= 2.5, "{slot} on a band over {background:?} is {r:.2}");
                }
            }
            let r = contrast(t.accent_text, t.accent);
            assert!(r >= 4.5, "the active tab is {r:.2}");
        }
    }

    /// The bands are a tint of the paper, not a slab over it, and still
    /// tell the sessions apart.
    #[test]
    fn the_session_bands_are_tints_that_stand_apart() {
        for (text, background) in PAPERS {
            let t = on_canvas(canvas(text, background));
            let bg = Color::Rgb(background.0, background.1, background.2);
            for (what, a, b) in [
                ("pre", t.pre_market_bg, bg),
                ("post", t.post_market_bg, bg),
                ("pre/post", t.pre_market_bg, t.post_market_bg),
            ] {
                let d = delta_e(a, b);
                assert!(d >= 5.5, "{what} on {background:?} is {d:.1} apart");
            }
            for band in [t.pre_market_bg, t.post_market_bg, t.selection] {
                let r = contrast(band, bg);
                assert!(r < 1.4, "a slab over {background:?}: {r:.2}");
            }
        }
    }

    /// A key sits on a soft plate, not on an inverted one.
    #[test]
    fn key_plates_are_soft_on_a_light_terminal() {
        for (text, background) in PAPERS {
            let t = on_canvas(canvas(text, background));
            let bg = Color::Rgb(background.0, background.1, background.2);
            let plate = t.plate(t.background).bg.expect("a plate has a color");
            let r = contrast(plate, bg);
            assert!((1.1..1.6).contains(&r), "plate on {background:?}: {r:.2}");
        }
    }

    #[test]
    fn without_truecolor_only_indexed_colors_are_used() {
        let t = on_canvas(Canvas {
            truecolor: false,
            ..canvas((0, 0, 0), (255, 255, 255))
        });
        for color in [t.accent, t.flat, t.pre_market_bg, t.post_market_bg, t.up] {
            assert!(!matches!(color, Color::Rgb(..)), "{color:?}");
        }
        assert_ne!(t.pre_market_bg, Theme::DEFAULT.pre_market_bg);
    }
}
