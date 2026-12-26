//! Lines of text some of whose words a click acts on: the web pages a card
//! or a hint names, and the keys a hint line lists. With the mouse captured
//! the terminal follows no links itself, so a page named on screen has to
//! be a region of its own, on the cells the words are really drawn on.
//!
//! A `Marked` line carries its marks as offsets, so whoever lays it out
//! (scrolled, centered, in a border) says where it went and the marks land
//! there, clipped to what is on screen.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::app::with_utm;
use crate::keymap::Action;
use crate::theme::Theme;
pub use crate::ui::hits::Mark;
use crate::ui::hits::{Hits, Modal, Press};
use crate::ui::keycap;

/// AlphAI's own site, as a line names its page there.
pub const SITE: &str = "alphai.io";

/// A line and its marked words: offset from the line's start, width.
#[derive(Clone, Debug, Default)]
pub struct Marked {
    pub line: Line<'static>,
    marks: Vec<(u16, u16, Mark)>,
}

/// A page's name on screen: the accent, underlined, as a browser would.
pub fn link_style(theme: &Theme) -> Style {
    Style::new()
        .fg(theme.accent)
        .add_modifier(Modifier::UNDERLINED)
}

impl From<Line<'static>> for Marked {
    fn from(line: Line<'static>) -> Self {
        Self {
            line,
            marks: Vec::new(),
        }
    }
}

impl Marked {
    pub fn push(&mut self, text: impl Into<String>, style: Style) {
        self.line.push_span(Span::styled(text.into(), style));
    }

    pub fn push_marked(&mut self, text: impl Into<String>, style: Style, mark: Mark) {
        let at = self.line.width() as u16;
        let text = text.into();
        self.marks.push((at, text.width() as u16, mark));
        self.push(text, style);
    }

    /// A page's name: a link where the page is known, `plain` where not.
    pub fn push_page(
        &mut self,
        text: impl Into<String>,
        plain: Style,
        page: Option<String>,
        theme: &Theme,
    ) {
        match page {
            Some(url) => self.push_marked(text, link_style(theme), Mark::Page(url)),
            None => self.push(text, plain),
        }
    }

    /// `text` in `style` with the first `name` in it marked, when it is
    /// there: a page drawn as a link, a key left as the text has it.
    pub fn naming(text: &str, style: Style, name: &str, mark: Mark, theme: &Theme) -> Self {
        let mut out = Self::default();
        match text.split_once(name).filter(|_| !name.is_empty()) {
            Some((before, after)) => {
                let named = match mark {
                    Mark::Page(_) => link_style(theme),
                    Mark::Key(_) => style,
                };
                out.push(before, style);
                out.push_marked(name, named, mark);
                out.push(after, style);
            }
            None => out.push(text, style),
        }
        out
    }

    /// Makes the first `name` in a finished line press `press`.
    pub fn mark_name(&mut self, name: &str, press: Press) {
        let text = self.line.to_string();
        if let Some((before, _)) = text.split_once(name).filter(|_| !name.is_empty()) {
            let at = before.width() as u16;
            self.marks.push((at, name.width() as u16, Mark::Key(press)));
        }
    }

    /// The app's own copy in `style`, with every page it names a link (see
    /// `PAGES`).
    pub fn copy(text: &str, style: Style, theme: &Theme) -> Self {
        let mut out = Self::default();
        out.push_copy(text, style, theme);
        out
    }

    pub fn push_copy(&mut self, text: &str, style: Style, theme: &Theme) {
        let mut rest = text;
        while let Some((at, len)) = first_page(rest) {
            let name = &rest[at..at + len];
            if at > 0 {
                self.push(&rest[..at], style);
            }
            let url = with_utm(&format!("https://{name}"));
            self.push_marked(name, link_style(theme), Mark::Page(url));
            rest = &rest[at + len..];
        }
        if !rest.is_empty() {
            self.push(rest, style);
        }
    }

    /// Makes everything pushed since the line was `at` cells wide press
    /// `press`: a key on its plate and the words around it.
    pub fn mark_from(&mut self, at: usize, press: Press) {
        let width = self.line.width().saturating_sub(at) as u16;
        self.marks.push((at as u16, width, Mark::Key(press)));
    }

    /// Records the marks of a line drawn at `x`, `y`, as far as `clip`
    /// shows them.
    pub fn record(&self, hits: &mut Hits, x: u16, y: u16, clip: Rect) {
        self.record_on(hits.drawn_on(), hits, x, y, clip);
    }

    /// `record` for the footer, which names the keys of an overlay before
    /// that is drawn.
    pub fn record_on(&self, on: Option<Modal>, hits: &mut Hits, x: u16, y: u16, clip: Rect) {
        for (at, width, mark) in &self.marks {
            let area = Rect::new(x.saturating_add(*at), y, *width, 1).intersection(clip);
            hits.text(on, area, mark.clone());
        }
    }

    /// `record` for the title of a framed panel: it starts one cell in from
    /// the corner, on the row `y` of the border.
    pub fn record_title(&self, hits: &mut Hits, panel: Rect, y: u16) {
        let clip = Rect::new(panel.x + 1, y, panel.width.saturating_sub(2), 1);
        self.record(hits, panel.x + 1, y, clip);
    }

    /// `record_title` for a title in the right corner.
    pub fn record_right(&self, hits: &mut Hits, panel: Rect, y: u16) {
        let clip = Rect::new(panel.x + 1, y, panel.width.saturating_sub(2), 1);
        let x = clip.right().saturating_sub(self.line.width() as u16);
        self.record(hits, x.max(clip.x), y, clip);
    }
}

/// Where a line `width` wide starts when a paragraph centers it in `area`.
pub fn centered_x(area: Rect, width: u16) -> u16 {
    area.x + (area.width / 2).saturating_sub(width / 2)
}

/// Records `lines` drawn from the top of `inner` with the first `scroll` of
/// them above it. Only for lines no wider than `inner`: a paragraph that
/// wraps would move every line below the first long one.
pub fn record_lines(hits: &mut Hits, lines: &[Marked], inner: Rect, scroll: u16) {
    for (i, line) in lines.iter().enumerate().skip(usize::from(scroll)) {
        let row = i - usize::from(scroll);
        if row >= usize::from(inner.height) {
            break;
        }
        line.record(hits, inner.x, inner.y + row as u16, inner);
    }
}

/// `parts` joined by a middle dot, on as many rows as `width` asks for. A
/// part is never split between rows, so its mark stays one region.
pub fn flow(parts: Vec<(String, Option<Mark>)>, width: u16, theme: &Theme) -> Vec<Marked> {
    const DOT: &str = " · ";
    let mut rows = vec![Marked::default()];
    for (text, mark) in parts {
        let used = rows.last().map_or(0, |row| row.line.width());
        if used > 0 && used + DOT.width() + text.width() > usize::from(width) {
            rows.push(Marked::default());
        } else if used > 0 {
            rows.last_mut().unwrap().push(DOT, theme.subtle());
        }
        let text = super::ellipsize(&text, usize::from(width));
        let row = rows.last_mut().unwrap();
        match mark {
            Some(mark @ Mark::Page(_)) => row.push_marked(text, link_style(theme), mark),
            Some(mark) => row.push_marked(text, theme.subtle(), mark),
            None => row.push(text, theme.subtle()),
        }
    }
    rows
}

/// One hint of a hint line: the key as drawn, its word, and what a click on
/// the two presses. No key (or no press) is plain text.
pub type Hint<'a> = (&'a str, &'a str, Option<Press>);

/// A line of hints, ` key word · key word`. The keys a click presses sit on
/// a `plate`, the way the footer draws them; the rest stays plain.
pub fn hint_line(hints: &[Hint], plate: Style, theme: &Theme) -> Marked {
    let mut out = Marked::default();
    for (i, (key, word, press)) in hints.iter().enumerate() {
        out.push(if i == 0 { " " } else { " · " }, theme.subtle());
        let at = out.line.width();
        let key_style = if press.is_some() {
            plate
        } else {
            theme.subtle()
        };
        if !key.is_empty() {
            out.push(*key, key_style);
        }
        if !word.is_empty() {
            let gap = if key.is_empty() { "" } else { " " };
            out.push(format!("{gap}{word}"), theme.subtle());
        }
        if let Some(press) = press {
            out.mark_from(at, *press);
        }
    }
    out
}

/// What a reading overlay offers on its frame, where it stays with the
/// footer hidden.
pub fn reading_keys(theme: &Theme) -> Marked {
    let hints = [
        ("⏎", "open", Some(Press::Action(Action::Open))),
        ("esc", "close", Some(Press::ESC)),
    ];
    let mut out = hint_line(&hints, keycap::key_style(theme), theme);
    out.push(" ", theme.subtle());
    out
}

/// The sites the app's own copy names: AlphAI's, and where the keys of the
/// other price sources come from. A list rather than anything shaped like a
/// host name, because the same lines carry error texts from the network.
const PAGES: [&str; 4] = [SITE, "finnhub.io", "alpaca.markets", "tiingo.com"];

/// The first page named in `text`: where, and how long with its path.
fn first_page(text: &str) -> Option<(usize, usize)> {
    PAGES
        .iter()
        .filter_map(|host| {
            text.match_indices(host).find_map(|(at, _)| {
                // Not the tail of another name: api.alphai.io, my-tiingo.com.
                let before = text[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || "./-_@".contains(c)) {
                    return None;
                }
                let after = &text[at + host.len()..];
                let path = if after.starts_with('/') {
                    after
                        .find(|c: char| !(c.is_ascii_alphanumeric() || "/-_".contains(c)))
                        .unwrap_or(after.len())
                } else if after.starts_with(|c: char| c.is_alphanumeric() || c == '-') {
                    return None;
                } else {
                    0
                };
                Some((at, host.len() + path))
            })
        })
        .min_by_key(|(at, _)| *at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::registry::SOURCES;

    fn pages(text: &str) -> Vec<String> {
        let theme = Theme::default();
        Marked::copy(text, Style::new(), &theme)
            .marks
            .into_iter()
            .map(|(at, width, mark)| match mark {
                Mark::Page(url) => {
                    let shown = &text[usize::from(at)..usize::from(at + width)];
                    assert!(url.contains(shown), "{url} is not {shown}");
                    url
                }
                Mark::Key(_) => unreachable!("copy marks pages only"),
            })
            .collect()
    }

    #[test]
    fn our_copy_links_the_pages_it_names_and_nothing_else() {
        assert_eq!(
            pages("free at alphai.io/developers. Prices: tiingo.com; done"),
            [
                "https://alphai.io/developers?utm_source=alphai-tui",
                "https://tiingo.com?utm_source=alphai-tui"
            ]
        );
        assert!(pages("https://api.alphai.io timed out, see config.toml").is_empty());
        assert!(pages("alphai.iox my-tiingo.com you@alphai.io").is_empty());
        // Whatever signup a source adds, its page is on the list.
        for source in SOURCES.iter().filter(|s| !s.signup.is_empty()) {
            assert_eq!(pages(source.signup).len(), 1, "{}", source.id);
        }
    }

    #[test]
    fn marks_follow_the_scroll_and_leave_with_their_line() {
        let theme = Theme::default();
        let lines = [
            Marked::from(Line::from("first")),
            Marked::copy("at alphai.io now", Style::new(), &theme),
        ];
        let inner = Rect::new(10, 5, 9, 2);
        let mut hits = Hits::default();
        record_lines(&mut hits, &lines, inner, 0);
        // Cut where the pane ends: the rest of the name is not on screen.
        assert_eq!(hits.links[0].area, Rect::new(13, 6, 6, 1));
        let mut hits = Hits::default();
        record_lines(&mut hits, &lines, inner, 1);
        assert_eq!(hits.links[0].area.y, 5);
        let mut hits = Hits::default();
        record_lines(&mut hits, &lines, inner, 2);
        assert!(hits.links.is_empty());
    }

    #[test]
    fn a_flow_breaks_between_its_parts() {
        let theme = Theme::default();
        let page = |s: &str| (s.to_string(), Some(Mark::Page(s.to_string())));
        let rows = flow(
            vec![page("alphai.io"), page("example.com"), ("5h".into(), None)],
            20,
            &theme,
        );
        let texts: Vec<String> = rows.iter().map(|r| r.line.to_string()).collect();
        assert_eq!(texts, ["alphai.io", "example.com · 5h"]);
        assert_eq!(rows[1].marks[0].0, 0);
    }
}
