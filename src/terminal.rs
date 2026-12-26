//! What the app asks of the terminal beyond drawing: optional synchronized
//! frames, using only capabilities it advertises (no terminal-name guesses
//! or passthrough), the bell, and one question at startup about its colors.
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::theme::Canvas;

/// The terminal's own text and background colors, which no capability
/// advertises: without them the default theme cannot tell a white terminal
/// from a black one. The question is OSC 10 and 11, and the answer comes
/// back on stdin as if somebody typed it: `Alt-]`, `11;rgb:1e1e/1e1e/2e2e`,
/// `Ctrl-G`. Every one of those letters is a key of this app (`d` drops a
/// ticker from the saved list), and nothing says when the answer arrives, so
/// it is read here, off the same stream as the keys, for as long as the app
/// runs. Waiting for it before the stream opens would leave a late one, or
/// one with a key press in front, to be pressed.
pub struct Colors {
    asked: Option<Instant>,
    /// The answer being spelled, and when its last letter came.
    reply: Option<(String, Instant)>,
    text: Option<(u8, u8, u8)>,
    background: Option<(u8, u8, u8)>,
    truecolor: bool,
}

/// What a key turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A key somebody pressed.
    Key,
    /// A part of an answer.
    Reply,
    /// The end of one, and with it the colors.
    Canvas(Canvas),
}

const ASK: &[u8] = b"\x1b]10;?\x07\x1b]11;?\x07";
/// How long the first frame waits to be drawn in the right colors. A local
/// terminal answers within a few milliseconds.
const FIRST_FRAME: Duration = Duration::from_millis(100);
/// A longer pause ends an answer that never finished, so that a stray
/// `Alt-]` cannot take the keyboard away.
const PAUSE: Duration = Duration::from_secs(2);
const LONGEST: usize = 40;

impl Colors {
    /// Raw mode has to be on, or the terminal would echo the answer.
    pub fn ask(out: &mut impl Write, now: Instant) -> io::Result<Self> {
        // Windows hands the answer over key by key with a bare Esc in front,
        // and Esc quits. A terminal without a name gets no questions.
        let ask = cfg!(unix)
            && io::stdout().is_terminal()
            && std::env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb");
        if ask {
            out.write_all(ASK)?;
            out.flush()?;
        }
        let truecolor = std::env::var("COLORTERM").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "truecolor" | "24bit"
            )
        });
        Ok(Self::new(ask.then_some(now), truecolor))
    }

    fn new(asked: Option<Instant>, truecolor: bool) -> Self {
        Self {
            asked,
            reply: None,
            text: None,
            background: None,
            truecolor,
        }
    }

    /// Until when the first frame should wait for the answer.
    pub fn hold(&self, now: Instant) -> Option<Instant> {
        self.asked
            .filter(|_| self.background.is_none())
            .map(|asked| asked + FIRST_FRAME)
            .filter(|until| now < *until)
    }

    pub fn hear(&mut self, key: &KeyEvent, now: Instant) -> Heard {
        if self.asked.is_none() {
            return Heard::Key;
        }
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let KeyCode::Char(c) = key.code else {
            return Heard::Key;
        };
        if alt && c == ']' {
            self.reply = Some((String::new(), now));
            return Heard::Reply;
        }
        let Some((spelled, last)) = &mut self.reply else {
            return Heard::Key;
        };
        if now.saturating_duration_since(*last) > PAUSE || spelled.len() >= LONGEST {
            self.reply = None;
            return Heard::Key;
        }
        if (ctrl && c == 'g') || (alt && c == '\\') {
            let spelled = std::mem::take(spelled);
            self.reply = None;
            return self.learn(&spelled).map_or(Heard::Reply, Heard::Canvas);
        }
        if alt || ctrl || !(c.is_ascii_hexdigit() || "rgb:/;?".contains(c)) {
            return Heard::Key;
        }
        spelled.push(c);
        *last = now;
        Heard::Reply
    }

    /// The colors once the background is known. The text's answer comes
    /// first; a terminal that has none gets black, what a light one writes in.
    fn learn(&mut self, reply: &str) -> Option<Canvas> {
        let (which, color) = reply.split_once(';')?;
        let color = Some(parse_color(color)?);
        match which {
            "10" => self.text = color,
            "11" => self.background = color,
            _ => return None,
        }
        Some(Canvas {
            text: self.text.unwrap_or_default(),
            background: self.background?,
            truecolor: self.truecolor,
        })
    }
}

/// `rgb:1e1e/1e1e/2e2e`: one to four hex digits a channel, `rgba:` with a
/// fourth channel nobody needs.
fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let mut channels = s
        .strip_prefix("rgb:")
        .or_else(|| s.strip_prefix("rgba:"))?
        .split('/')
        .map(|hex| {
            let digits = u32::try_from(hex.len()).ok().filter(|n| *n <= 4)?;
            let value = u32::from_str_radix(hex, 16).ok()?;
            let most = (1 << (4 * digits)) - 1;
            u8::try_from((value * 255 + most / 2) / most).ok()
        });
    Some((channels.next()??, channels.next()??, channels.next()??))
}

/// A terminal-configured audible or visual bell. Kept separate from frame
/// rendering so tests and redraws never play it accidentally.
pub fn bell(writer: &mut impl Write) -> io::Result<()> {
    writer.write_all(b"\x07")?;
    writer.flush()
}

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

/// The Sync terminfo extension advertises the actual sequence. Missing,
/// older, or non-DEC capabilities keep the ordinary renderer, including on
/// platforms without terminfo. Inside tmux this consults tmux's TERM, not
/// the outer terminal's inherited TERM_PROGRAM.
pub fn synchronized_output_supported() -> bool {
    #[cfg(unix)]
    {
        terminfo::Database::from_env()
            .ok()
            .is_some_and(|db| supports_sync(&db))
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
fn supports_sync(db: &terminfo::Database) -> bool {
    let Some(terminfo::capability::Value::String(sequence)) = db.raw("Sync") else {
        return false;
    };
    terminfo::expand!(sequence.as_slice(); 1).ok().as_deref() == Some(BEGIN)
        && terminfo::expand!(sequence.as_slice(); 0).ok().as_deref() == Some(END)
}

/// End the synchronized frame on draw errors and unwinding too. Keep the
/// guard outside the draw closure, so a failed render cannot freeze output.
pub fn draw_frame<T>(
    writer: &mut impl Write,
    synchronized: bool,
    draw: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let mut frame = FrameGuard {
        writer,
        active: synchronized,
    };
    if synchronized {
        frame.writer.write_all(BEGIN)?;
        frame.writer.flush()?;
    }
    let result = draw();
    let end = frame.finish();
    result.and_then(|value| end.map(|()| value))
}

struct FrameGuard<'a, W: Write> {
    writer: &'a mut W,
    active: bool,
}

impl<W: Write> FrameGuard<'_, W> {
    fn finish(&mut self) -> io::Result<()> {
        if self.active {
            self.writer.write_all(END)?;
            self.writer.flush()?;
            self.active = false;
        }
        Ok(())
    }
}

impl<W: Write> Drop for FrameGuard<'_, W> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys crossterm makes of these bytes.
    fn keys(bytes: &[u8]) -> Vec<KeyEvent> {
        let mut keys = Vec::new();
        let mut mods = KeyModifiers::NONE;
        for &b in bytes {
            let (c, held) = match b {
                0x1b => {
                    mods = KeyModifiers::ALT;
                    continue;
                }
                0x01..=0x1a => ((b - 1 + b'a') as char, KeyModifiers::CONTROL),
                _ if b.is_ascii_uppercase() => (b as char, KeyModifiers::SHIFT),
                _ => (b as char, KeyModifiers::NONE),
            };
            keys.push(KeyEvent::new(KeyCode::Char(c), mods | held));
            mods = KeyModifiers::NONE;
        }
        keys
    }

    fn hear(colors: &mut Colors, bytes: &[u8], now: Instant) -> Vec<Heard> {
        keys(bytes).iter().map(|k| colors.hear(k, now)).collect()
    }

    const MOCHA: &[u8] = b"\x1b]10;rgb:cdcd/d6d6/f4f4\x07\x1b]11;rgb:1e1e/1e1e/2e2e\x07";

    /// `d` drops a ticker from the saved watchlist, and most dark palettes
    /// have one in their text color.
    #[test]
    fn an_answer_never_presses_a_key_however_late_it_is() {
        let asked = Instant::now();
        for late in [0, 1, 90, 7200] {
            let mut colors = Colors::new(Some(asked), true);
            let now = asked + Duration::from_secs(late);
            // Somebody was typing, too.
            assert_eq!(hear(&mut colors, b"jd", now), [Heard::Key; 2]);
            let heard = hear(&mut colors, MOCHA, now);
            assert!(!heard.contains(&Heard::Key), "{late}: {heard:?}");
            let canvas = Canvas {
                text: (0xcd, 0xd6, 0xf4),
                background: (0x1e, 0x1e, 0x2e),
                truecolor: true,
            };
            assert_eq!(heard.last(), Some(&Heard::Canvas(canvas)));
            assert_eq!(hear(&mut colors, b"d", now), [Heard::Key]);
            // A multiplexer with two windows attached answers for both.
            assert!(!hear(&mut colors, MOCHA, now).contains(&Heard::Key));
        }
    }

    #[test]
    fn an_arrow_in_the_middle_is_a_key_and_the_answer_goes_on() {
        let now = Instant::now();
        let mut colors = Colors::new(Some(now), true);
        let (head, tail) = MOCHA.split_at(12);
        assert!(!hear(&mut colors, head, now).contains(&Heard::Key));
        let down = KeyEvent::from(KeyCode::Down);
        assert_eq!(colors.hear(&down, now), Heard::Key);
        let heard = hear(&mut colors, tail, now);
        assert!(!heard.contains(&Heard::Key), "{heard:?}");
        assert!(matches!(heard.last(), Some(Heard::Canvas(_))));
    }

    #[test]
    fn a_lone_alt_bracket_gives_the_keyboard_back() {
        let now = Instant::now();
        let mut colors = Colors::new(Some(now), true);
        assert_eq!(hear(&mut colors, b"\x1b]", now), [Heard::Reply]);
        // Nothing an answer is spelled with, so a key at once.
        assert_eq!(hear(&mut colors, b"q", now), [Heard::Key]);
        let later = now + PAUSE + Duration::from_millis(1);
        assert_eq!(hear(&mut colors, b"dd", later), [Heard::Key; 2]);
        // Where nothing was asked, nothing is an answer.
        let mut silent = Colors::new(None, true);
        assert!(
            hear(&mut silent, MOCHA, now)
                .iter()
                .all(|h| *h == Heard::Key)
        );
    }

    #[test]
    fn the_first_frame_waits_for_the_background_and_not_for_long() {
        let now = Instant::now();
        let mut colors = Colors::new(Some(now), true);
        assert_eq!(colors.hold(now), Some(now + FIRST_FRAME));
        assert_eq!(colors.hold(now + FIRST_FRAME), None);
        hear(&mut colors, MOCHA, now);
        assert_eq!(colors.hold(now), None);
        assert_eq!(Colors::new(None, true).hold(now), None);
    }

    #[test]
    fn colors_are_read_at_every_depth_terminals_write_them() {
        assert_eq!(parse_color("rgb:ffff/8080/0000"), Some((255, 128, 0)));
        assert_eq!(parse_color("rgb:ff/80/00"), Some((255, 128, 0)));
        assert_eq!(parse_color("rgb:f/8/0"), Some((255, 136, 0)));
        assert_eq!(parse_color("rgba:FFFF/8080/0000/cccc"), Some((255, 128, 0)));
        for bad in ["", "rgb:", "rgb:ff/80", "rgb:fffff/0/0", "?", "#ffffff"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        // The other terminator, and a terminal that only tells its background.
        let mut colors = Colors::new(Some(Instant::now()), false);
        let heard = hear(&mut colors, b"\x1b]11;rgb:ff/ff/ff\x1b\\", Instant::now());
        let Some(Heard::Canvas(canvas)) = heard.last() else {
            panic!("{heard:?}");
        };
        assert_eq!(
            (canvas.text, canvas.background),
            ((0, 0, 0), (255, 255, 255))
        );
    }

    #[test]
    fn bell_is_flushed_after_the_synchronized_frame() {
        #[derive(Default)]
        struct Output {
            bytes: Vec<u8>,
            flushes: usize,
        }
        impl Write for Output {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.flushes += 1;
                Ok(())
            }
        }
        let mut output = Output::default();
        draw_frame(&mut output, true, || Ok(())).unwrap();
        let before = output.flushes;
        bell(&mut output).unwrap();
        assert_eq!(output.bytes, [BEGIN, END, b"\x07"].concat());
        assert_eq!(output.flushes, before + 1);
    }

    #[test]
    fn ordinary_frames_emit_no_extensions() {
        let mut bytes = Vec::new();
        assert_eq!(draw_frame(&mut bytes, false, || Ok(42)).unwrap(), 42);
        assert!(bytes.is_empty());
    }

    #[test]
    fn synchronized_frames_end_on_success_error_and_panic() {
        for fail in [false, true] {
            let mut bytes = Vec::new();
            let result = draw_frame(&mut bytes, true, || {
                if fail {
                    Err(io::Error::other("draw failed"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(result.is_err(), fail);
            assert_eq!(bytes, [BEGIN, END].concat());
        }
        let mut bytes = Vec::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = draw_frame::<()>(&mut bytes, true, || panic!("draw failed"));
        }));
        assert!(result.is_err());
        assert_eq!(bytes, [BEGIN, END].concat());
    }

    #[cfg(unix)]
    #[test]
    fn only_an_advertised_dec_sync_pair_enables_frames() {
        for (sequence, expected) in [
            (None, false),
            (Some("unrecognized"), false),
            (Some("\x1b[?2026h"), false),
            (Some("\x1b[?2026%?%p1%{1}%-%tl%eh%;"), true),
        ] {
            let mut builder = terminfo::Database::new();
            builder.name("alphai-test");
            if let Some(sequence) = sequence {
                builder.raw("Sync", sequence);
            }
            assert_eq!(supports_sync(&builder.build().unwrap()), expected);
        }
    }
}
