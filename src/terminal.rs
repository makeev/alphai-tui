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
///
/// `Alt-]` is what crossterm makes of `ESC ]`. When a read ends between the
/// two bytes, or somebody pressed Esc right before the answer, it makes a
/// bare Esc and a plain `]` of them, and Esc quits. So keys that may be the
/// head of an answer are held for a moment: they either turn out to be one,
/// or go on to be pressed, in order.
pub struct Colors {
    asked: Option<Instant>,
    /// Keys that may be the head of an answer.
    held: Vec<KeyEvent>,
    /// The answer being spelled, once its head left no doubt.
    reply: Option<String>,
    /// When the last piece of either came.
    last: Instant,
    /// A bare Esc that was not held, and the character that would show it to
    /// have been a part of an answer after all.
    escaped: Option<(Instant, char)>,
    text: Option<(u8, u8, u8)>,
    background: Option<(u8, u8, u8)>,
    truecolor: bool,
}

/// What a key turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Keys somebody pressed: this one with any held before it, or none yet.
    Keys(Vec<KeyEvent>),
    /// The end of an answer, and with it the colors.
    Canvas(Canvas),
}

const ASK: &[u8] = b"\x1b]10;?\x07\x1b]11;?\x07";
/// How long the first frame waits to be drawn in the right colors. A local
/// terminal answers within a few milliseconds.
const FIRST_FRAME: Duration = Duration::from_millis(100);
/// How long a bare Esc waits for the rest of an answer, over a slow line too.
const ESC_HOLD: Duration = Duration::from_millis(250);
/// How long after the question a bare Esc is worth holding at all. Later, or
/// with both answers in, it acts at once, and only the letters after it are
/// looked at.
const EXPECTING: Duration = Duration::from_secs(30);
/// A longer pause ends an answer that never finished, so that a stray
/// `Alt-]` cannot take the keyboard away.
const PAUSE: Duration = Duration::from_secs(2);
const LONGEST: usize = 40;

/// Whether some keys can be the head of an answer.
enum Head {
    No,
    Maybe,
    /// The question it answers, as the answer spells it.
    Yes(String),
}

impl Colors {
    /// Raw mode has to be on, or the terminal would echo the answer.
    pub fn ask(out: &mut impl Write, now: Instant) -> io::Result<Self> {
        // On Windows the console, not the terminal, would have to pass the
        // answer on. A terminal without a name gets no questions.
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
        Ok(Self::new(ask, now, truecolor))
    }

    fn new(ask: bool, now: Instant, truecolor: bool) -> Self {
        Self {
            asked: ask.then_some(now),
            held: Vec::new(),
            reply: None,
            last: now,
            escaped: None,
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

    /// Whether the answers to the question asked are still on their way.
    fn expecting(&self, now: Instant) -> bool {
        (self.text.is_none() || self.background.is_none())
            && self
                .asked
                .is_some_and(|asked| now.saturating_duration_since(asked) < EXPECTING)
    }

    /// When the held keys stop waiting: the event loop wakes for it.
    pub fn held_until(&self, now: Instant) -> Option<Instant> {
        let esc = self.held.iter().all(is_esc);
        let wait = if esc || !self.expecting(now) {
            ESC_HOLD
        } else {
            PAUSE
        };
        (!self.held.is_empty()).then(|| self.last + wait)
    }

    /// The held keys nothing followed in time: they were pressed.
    pub fn release(&mut self, now: Instant) -> Vec<KeyEvent> {
        if self.held_until(now).is_none_or(|until| now < until) {
            return Vec::new();
        }
        if self.held.iter().all(is_esc) {
            self.escaped = Some((now, ']'));
        }
        std::mem::take(&mut self.held)
    }

    pub fn hear(&mut self, key: KeyEvent, now: Instant) -> Heard {
        if self.asked.is_none() {
            return Heard::Keys(vec![key]);
        }
        let mut pressed = self.release(now);
        if now.saturating_duration_since(self.last) > PAUSE
            || self.reply.as_ref().is_some_and(|r| r.len() >= LONGEST)
        {
            self.reply = None;
        }
        if self.escaped_as(&key, '\\', now) {
            self.escaped = None;
            return Heard::Keys(pressed);
        }
        if let Some(spelled) = &mut self.reply {
            if let Some(c) = plain(&key).filter(|c| c.is_ascii_hexdigit() || "rgb:/;?".contains(*c))
            {
                spelled.push(c);
                self.last = now;
                return Heard::Keys(pressed);
            }
            // The two ways to end one, the second with a read in the middle.
            let cut = is_esc(&key) && is_whole(spelled);
            if cut || is_with(&key, KeyModifiers::CONTROL, 'g') || is_alt(&key, '\\') {
                let spelled = std::mem::take(spelled);
                self.reply = None;
                if cut {
                    self.escaped = Some((now, '\\'));
                }
                return self
                    .learn(&spelled)
                    .map_or(Heard::Keys(pressed), Heard::Canvas);
            }
            if !is_alt(&key, ']') {
                pressed.push(key);
                return Heard::Keys(pressed);
            }
            self.reply = None;
        }
        self.held.push(key);
        while !self.held.is_empty() {
            match self.head(now) {
                Head::Maybe => {
                    self.last = now;
                    break;
                }
                Head::Yes(spelled) => {
                    self.reply = Some(spelled);
                    self.held.clear();
                    self.last = now;
                }
                Head::No => {
                    let first = self.held.remove(0);
                    self.escaped = is_esc(&first).then_some((now, ']'));
                    pressed.push(first);
                }
            }
        }
        Heard::Keys(pressed)
    }

    /// `ESC ] 1 0 ;` or `ESC ] 1 1 ;`, with the first two in one key or two.
    fn head(&self, now: Instant) -> Head {
        let rest = match self.held.as_slice() {
            [esc] if is_esc(esc) => {
                return if self.expecting(now) {
                    Head::Maybe
                } else {
                    Head::No
                };
            }
            [open, rest @ ..] if is_alt(open, ']') || self.escaped_as(open, ']', now) => rest,
            [esc, open, rest @ ..] if is_esc(esc) && plain(open) == Some(']') => rest,
            _ => return Head::No,
        };
        match rest.iter().map(plain).collect::<Option<String>>() {
            Some(s) if matches!(s.as_str(), "" | "1" | "10" | "11") => Head::Maybe,
            Some(s) if matches!(s.as_str(), "10;" | "11;") => Head::Yes(s),
            _ => Head::No,
        }
    }

    /// Whether `key` is the character that the last bare Esc was waiting for.
    fn escaped_as(&self, key: &KeyEvent, c: char, now: Instant) -> bool {
        plain(key) == Some(c)
            && self.escaped.is_some_and(|(at, wanted)| {
                wanted == c && now.saturating_duration_since(at) <= PAUSE
            })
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

fn is_esc(key: &KeyEvent) -> bool {
    key.code == KeyCode::Esc && key.modifiers.is_empty()
}

fn is_with(key: &KeyEvent, held: KeyModifiers, c: char) -> bool {
    key.code == KeyCode::Char(c) && key.modifiers.contains(held)
}

fn is_alt(key: &KeyEvent, c: char) -> bool {
    is_with(key, KeyModifiers::ALT, c)
}

/// The character of a key pressed with nothing but Shift.
fn plain(key: &KeyEvent) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => Some(c),
        _ => None,
    }
}

/// Whether an answer has all its digits: terminals write every channel in
/// the same number of them, so a color cut short does not pass.
fn is_whole(reply: &str) -> bool {
    let Some((_, color)) = reply.split_once(';') else {
        return false;
    };
    let (channels, digits) = match (color.strip_prefix("rgb:"), color.strip_prefix("rgba:")) {
        (Some(digits), _) => (3, digits),
        (_, Some(digits)) => (4, digits),
        _ => return false,
    };
    let mut lens = digits.split('/').map(str::len);
    let first = lens.next().unwrap_or(0);
    first > 0 && digits.split('/').count() == channels && lens.all(|len| len == first)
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

    /// The keys crossterm makes of these bytes, when they all come in one
    /// read: an ESC and what follows are one key, two of them a bare Esc.
    fn keys(bytes: &[u8]) -> Vec<KeyEvent> {
        let mut keys = Vec::new();
        let mut rest = bytes;
        while let [b, tail @ ..] = rest {
            let mut held = KeyModifiers::NONE;
            let (mut b, mut tail) = (*b, tail);
            if b == 0x1b {
                match tail {
                    [] | [0x1b, ..] => {
                        keys.push(KeyEvent::from(KeyCode::Esc));
                        rest = tail.get(1..).unwrap_or_default();
                        continue;
                    }
                    [next, after @ ..] => {
                        held = KeyModifiers::ALT;
                        (b, tail) = (*next, after);
                    }
                }
            }
            let (c, own) = match b {
                0x01..=0x1a => ((b - 1 + b'a') as char, KeyModifiers::CONTROL),
                _ if b.is_ascii_uppercase() => (b as char, KeyModifiers::SHIFT),
                _ => (b as char, KeyModifiers::NONE),
            };
            keys.push(KeyEvent::new(KeyCode::Char(c), held | own));
            rest = tail;
        }
        keys
    }

    /// What gets pressed when `bytes` come in one read, and the last colors.
    fn hear(colors: &mut Colors, bytes: &[u8], now: Instant) -> (Vec<KeyEvent>, Option<Canvas>) {
        let (mut pressed, mut canvas) = (Vec::new(), None);
        for key in keys(bytes) {
            match colors.hear(key, now) {
                Heard::Keys(keys) => pressed.extend(keys),
                Heard::Canvas(c) => canvas = Some(c),
            }
        }
        (pressed, canvas)
    }

    const MOCHA: &[u8] = b"\x1b]10;rgb:cdcd/d6d6/f4f4\x07\x1b]11;rgb:1e1e/1e1e/2e2e\x07";
    const MOCHA_ST: &[u8] = b"\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\";
    const CANVAS: Canvas = Canvas {
        text: (0xcd, 0xd6, 0xf4),
        background: (0x1e, 0x1e, 0x2e),
        truecolor: true,
    };
    const NOTHING: Vec<KeyEvent> = Vec::new();

    fn esc() -> KeyEvent {
        KeyEvent::from(KeyCode::Esc)
    }

    /// `d` drops a ticker from the saved watchlist, and most dark palettes
    /// have one in their text color.
    #[test]
    fn an_answer_never_presses_a_key_however_late_it_is() {
        let asked = Instant::now();
        for late in [0, 1, 90, 7200] {
            for answer in [MOCHA, MOCHA_ST] {
                let mut colors = Colors::new(true, asked, true);
                let now = asked + Duration::from_secs(late);
                // Somebody was typing, too.
                assert_eq!(hear(&mut colors, b"jd", now), (keys(b"jd"), None));
                assert_eq!(hear(&mut colors, answer, now), (NOTHING, Some(CANVAS)));
                assert_eq!(hear(&mut colors, b"d", now), (keys(b"d"), None));
                // A multiplexer with two windows attached answers for both.
                assert_eq!(hear(&mut colors, answer, now).0, NOTHING);
            }
        }
    }

    /// A read can end anywhere, right after an ESC as well, which makes a
    /// bare Esc of it. That key quits, and the letters after it are keys.
    #[test]
    fn an_answer_cut_by_a_read_never_presses_a_key() {
        let asked = Instant::now();
        for answer in [MOCHA, MOCHA_ST] {
            for cut in 0..=answer.len() {
                for pause in [0, 1, 20, 240] {
                    let mut colors = Colors::new(true, asked, true);
                    let (head, tail) = answer.split_at(cut);
                    let first = hear(&mut colors, head, asked);
                    let later = asked + Duration::from_millis(pause);
                    assert_eq!(first.0, NOTHING, "{cut} {pause}");
                    assert_eq!(colors.release(later), NOTHING, "{cut} {pause}");
                    let (pressed, canvas) = hear(&mut colors, tail, later);
                    assert_eq!(pressed, NOTHING, "{cut} {pause}");
                    assert_eq!(canvas.or(first.1), Some(CANVAS), "{cut} {pause}");
                    // The keyboard is back, Esc included.
                    assert_eq!(hear(&mut colors, b"d", later).0, keys(b"d"));
                    assert_eq!(hear(&mut colors, b"\x1b", later).0, [esc()]);
                }
            }
        }
    }

    /// Past the time an Esc is held for, it acts. The letters still do not.
    #[test]
    fn after_an_esc_that_acted_the_answer_is_still_not_typed() {
        let asked = Instant::now();
        // While the answer was expected, and long after.
        for (at, held) in [(0, true), (600, false)] {
            let mut colors = Colors::new(true, asked, true);
            let now = asked + Duration::from_secs(at);
            let (pressed, _) = hear(&mut colors, b"\x1b", now);
            assert_eq!(pressed.is_empty(), held);
            let later = now + Duration::from_millis(700);
            assert_eq!(colors.release(later).is_empty(), !held);
            assert_eq!(
                hear(&mut colors, &MOCHA[1..], later),
                (NOTHING, Some(CANVAS))
            );
        }
        // An Esc of somebody's own, in one read with the answer.
        let mut colors = Colors::new(true, asked, true);
        let bytes = [b"\x1b", MOCHA].concat();
        assert_eq!(hear(&mut colors, &bytes, asked), (NOTHING, Some(CANVAS)));
    }

    #[test]
    fn a_held_esc_is_pressed_when_nothing_or_something_else_follows() {
        let now = Instant::now();
        let mut colors = Colors::new(true, now, true);
        assert_eq!(hear(&mut colors, b"\x1b", now).0, NOTHING);
        assert_eq!(colors.held_until(now), Some(now + ESC_HOLD));
        assert_eq!(colors.release(now), NOTHING);
        assert_eq!(colors.release(now + ESC_HOLD), [esc()]);
        assert_eq!(colors.held_until(now + ESC_HOLD), None);
        // The next key lets it go at once, and both arrive in order.
        let mut colors = Colors::new(true, now, true);
        hear(&mut colors, b"\x1b", now);
        let down = KeyEvent::from(KeyCode::Down);
        assert_eq!(colors.hear(down, now), Heard::Keys(vec![esc(), down]));
        // Typing that only looks like a head is typing.
        for typed in [b"\x1b]2d".as_slice(), b"\x1b]1d", b"\x1b]12"] {
            let mut colors = Colors::new(true, now, true);
            assert_eq!(hear(&mut colors, typed, now), (keys(typed), None));
        }
    }

    #[test]
    fn an_arrow_in_the_middle_is_a_key_and_the_answer_goes_on() {
        let now = Instant::now();
        for foreign in [KeyEvent::from(KeyCode::Down), esc()] {
            let mut colors = Colors::new(true, now, true);
            let (head, tail) = MOCHA.split_at(12);
            assert_eq!(hear(&mut colors, head, now), (NOTHING, None));
            assert_eq!(colors.hear(foreign, now), Heard::Keys(vec![foreign]));
            assert_eq!(hear(&mut colors, tail, now), (NOTHING, Some(CANVAS)));
        }
    }

    #[test]
    fn a_lone_alt_bracket_gives_the_keyboard_back() {
        let now = Instant::now();
        let mut colors = Colors::new(true, now, true);
        assert_eq!(hear(&mut colors, b"\x1b]", now).0, NOTHING);
        // Nothing an answer is spelled with, so both keys at once.
        assert_eq!(hear(&mut colors, b"q", now).0, keys(b"\x1b]q"));
        // Somebody's own binding: with the answers in, it hardly waits.
        hear(&mut colors, MOCHA, now);
        assert_eq!(hear(&mut colors, b"\x1b]", now).0, NOTHING);
        assert_eq!(colors.release(now + ESC_HOLD), keys(b"\x1b]"));
        // An answer that stops half way frees the letters after a pause.
        hear(&mut colors, b"\x1b]11;rgb:1e", now);
        let later = now + PAUSE + Duration::from_millis(1);
        assert_eq!(hear(&mut colors, b"dd", later).0, keys(b"dd"));
        // Where nothing was asked, nothing is an answer.
        let mut silent = Colors::new(false, now, true);
        assert_eq!(hear(&mut silent, MOCHA, now), (keys(MOCHA), None));
    }

    #[test]
    fn the_first_frame_waits_for_the_background_and_not_for_long() {
        let now = Instant::now();
        let mut colors = Colors::new(true, now, true);
        assert_eq!(colors.hold(now), Some(now + FIRST_FRAME));
        assert_eq!(colors.hold(now + FIRST_FRAME), None);
        hear(&mut colors, MOCHA, now);
        assert_eq!(colors.hold(now), None);
        assert_eq!(Colors::new(false, now, true).hold(now), None);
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
        let now = Instant::now();
        let mut colors = Colors::new(true, now, false);
        let white = Canvas {
            text: (0, 0, 0),
            background: (255, 255, 255),
            truecolor: false,
        };
        assert_eq!(
            hear(&mut colors, b"\x1b]11;rgb:ff/ff/ff\x1b\\", now),
            (NOTHING, Some(white))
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
