//! What the last frame put where, for the mouse.
//!
//! The views are stateless renderers over `&mut App`, so there is no widget
//! tree to ask "what is under this cell". Instead every view records, while
//! it draws, the regions a click or the wheel can act on: the header pills,
//! the rail's peer tickers, the rows of each list with the index of the
//! first drawn row, the text panes that scroll, the Summary cards, the web
//! pages and keys named in the text and the modal on top, if any.
//! `App::handle_mouse` reads the record of the frame on screen; `ui::draw`
//! starts every frame from an empty one, so a region that was not drawn
//! cannot be hit.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};

/// A list of rows one cell tall, hit by row index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// The watchlist table (Table view and Split).
    Watchlist,
    /// A news or insider feed with a cursor (News and Insider views).
    Feed,
    /// The Split news strip, and the desk's top story as a row of it: a
    /// click brings the arrows there, the next one opens the card.
    NewsStrip,
    Portfolio,
    /// The Insider view's people mode: one row per reporting owner.
    People,
    Brief,
    /// The Radar list, by row of the reading.
    Radar,
    /// Rows of the agenda table, including its separators: the row index
    /// maps through `Hits::calendar_rows` to an agenda index.
    Calendar,
    /// The category picker's checklist.
    Categories,
    /// The ticker search results, by result index.
    TickerSearch,
}

/// A text pane the wheel scrolls, by the `App` field it moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// The article card pane beside or under a feed, or in the tickers'
    /// place on the Split desk (`card_scroll`).
    Card,
    /// The top story on the Split desk (`top_story`).
    TopStory,
    Brief,
    /// The earnings read (`earnings_scroll`).
    Earnings,
}

/// A pill in a panel title that acts on a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// The Insider list's label filter: this filter.
    InsiderFilter(crate::insider_decision::InsiderDecision),
    /// The Insider mode switch: the people (true) or the filings.
    InsiderPeople(bool),
    /// The score stepper of the visible feed: lower (-1) or raise (1).
    Score(i8),
    /// Whatever the key bound to this action does: a keycap or a footer
    /// hint. Never `Quit`, which no click should do by accident.
    Key(crate::keymap::Action),
    /// A chart preset, by its index in the preset table.
    Preset(usize),
    /// The News scope pill.
    NewsScope(crate::app::NewsScope),
    /// The News layout pill.
    NewsLayout(crate::app::NewsLayout),
    /// The Calendar filter pill.
    CalendarFilter(crate::ui::calendar::Filter),
    /// The Form 4 chart's window pill.
    InsiderWindow(crate::app::InsiderChartWindow),
    /// The Summary layout pill.
    SummaryLayout(crate::app::SummaryLayout),
    /// The Summary order pill.
    SummaryOrder(crate::app::SummaryOrder),
    /// The Split layout pill.
    SplitLayout(crate::app::SplitLayout),
    /// The Radar's scope pill: the market or the watchlist.
    RadarScope(crate::alphai::RadarScope),
    /// The Radar's window pill.
    RadarWindow(crate::alphai::RadarWindow),
}

impl Button {
    /// The action whose key the pill stands beside: a click on any of them
    /// does what that key does, or picks one of the values it cycles.
    pub fn action(self) -> Option<crate::keymap::Action> {
        use crate::keymap::Action;
        Some(match self {
            Self::Key(action) => action,
            Self::Preset(_) | Self::RadarWindow(_) => Action::NextPreset,
            Self::NewsScope(_)
            | Self::CalendarFilter(_)
            | Self::InsiderFilter(_)
            | Self::RadarScope(_)
            | Self::SummaryOrder(_) => Action::CycleScope,
            Self::NewsLayout(_)
            | Self::InsiderPeople(_)
            | Self::SplitLayout(_)
            | Self::SummaryLayout(_) => Action::CycleLayout,
            Self::InsiderWindow(_) => Action::InsiderChart,
            Self::Score(-1) => Action::ScoreDown,
            Self::Score(1) => Action::ScoreUp,
            Self::Score(_) => return None,
        })
    }
}

/// A key named in running text (a hint line, a status line, a pane's
/// title) rather than on a title pill. Kept apart from `Button`: the footer
/// drops every hint whose key a button already shows, and a word in a card
/// is no reason to lose the footer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// A fixed key of the overlay that drew it.
    Key(KeyEvent),
    /// Whatever is bound to this action, in the overlay or in the view.
    Action(crate::keymap::Action),
    /// The next page of the feed on screen: what `↓` on its last row does.
    Older,
    /// The digit of this view.
    View(usize),
}

impl Press {
    pub const ENTER: Self = Self::key(KeyCode::Enter);
    pub const ESC: Self = Self::key(KeyCode::Esc);
    pub const CLEAR: Self = Self::Key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));

    pub const fn key(code: KeyCode) -> Self {
        Self::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }
}

/// What a click on a marked word does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Opens this page.
    Page(String),
    /// Presses this key.
    Key(Press),
}

/// Something named in the text a click acts on, and the overlay it was
/// drawn in: an overlay takes every click, so nothing of the view under it
/// may answer one, even on a frame drawn before the overlay opened.
#[derive(Clone, Debug)]
pub struct TextHit<T> {
    pub area: Rect,
    pub on: Option<Modal>,
    pub target: T,
}

/// A part of a Settings row: the row's index in `settings_rows`, and the
/// key a click there sends once the cursor is on the row, if any.
pub type SettingHit = (usize, Option<KeyCode>);

/// The overlay on top of the view, when one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modal {
    Calendar,
    Help,
    Article,
    Categories,
    Settings,
    Prompt,
    TickerSearch,
}

#[derive(Clone, Debug)]
pub struct ListHit {
    /// The rows themselves: below the frame and any header row.
    pub area: Rect,
    /// Index of the row drawn at `area.y`, so a scrolled table maps right.
    pub first: usize,
    pub kind: ListKind,
}

#[derive(Debug, Default)]
pub struct Hits {
    /// The view pills in the header, by view index.
    pub pills: Vec<(Rect, usize)>,
    /// The peer tickers at the right end of the rail, by watchlist index.
    pub peers: Vec<(Rect, usize)>,
    pub lists: Vec<ListHit>,
    pub scrolls: Vec<(Rect, Scroll)>,
    /// The Summary cards, by watchlist index.
    pub cards: Vec<(Rect, usize)>,
    /// Title pills that act on a click.
    pub buttons: Vec<(Rect, Button)>,
    /// Agenda index of each row the Calendar table drew, in table order;
    /// `None` for a separator row.
    pub calendar_rows: Vec<Option<usize>>,
    /// The web pages named on screen, resolved while drawing: a feed that
    /// refetches between the frame and the click must not swap the page.
    pub links: Vec<TextHit<String>>,
    /// The keys named in hint lines, status lines and pane titles.
    pub keys: Vec<TextHit<Press>>,
    /// The Settings rows on screen, whole rows first and their parts after.
    pub settings: Vec<(Rect, SettingHit)>,
    /// The open overlay's box: a click outside a reading overlay closes it.
    pub modal: Option<(Rect, Modal)>,
    pub alert_banner: Option<Rect>,
}

impl Hits {
    /// Records the rows of a list drawn in `area` (frame and header already
    /// excluded) whose first drawn row has index `first`.
    pub fn list(&mut self, area: Rect, first: usize, kind: ListKind) {
        if !area.is_empty() {
            self.lists.push(ListHit { area, first, kind });
        }
    }

    /// Records an overlay's box on `area`. The footer's hints for it are
    /// already recorded; the ones the box covers go.
    pub fn overlay(&mut self, area: Rect, modal: Modal) {
        self.keys.retain(|k| !k.area.intersects(area));
        self.modal = Some((area, modal));
    }

    /// Records a marked word on `area`, drawn by `on` (the view, or an
    /// overlay).
    pub fn text(&mut self, on: Option<Modal>, area: Rect, mark: Mark) {
        if area.is_empty() {
            return;
        }
        match mark {
            Mark::Page(target) => self.links.push(TextHit { area, on, target }),
            Mark::Key(target) => self.keys.push(TextHit { area, on, target }),
        }
    }

    /// The overlay a region recorded now belongs to: the one drawn last.
    pub fn drawn_on(&self) -> Option<Modal> {
        self.modal.map(|(_, modal)| modal)
    }

    /// The rows of a framed table: inside the frame, below `header` rows.
    pub fn rows_area(inner: Rect, header: u16) -> Rect {
        Rect {
            y: inner.y.saturating_add(header),
            height: inner.height.saturating_sub(header),
            ..inner
        }
    }

    /// The list under `pos` and the index of the row there. The index may
    /// run past the list's length (a click on the blank rows under a short
    /// list); callers check it against what they show. The last recorded
    /// list wins where two overlap: overlays draw after the view under
    /// them, so a picker's rows cover the feed rows behind it.
    pub fn list_at(&self, pos: Position) -> Option<(ListKind, usize)> {
        self.lists
            .iter()
            .rev()
            .find(|l| l.area.contains(pos))
            .map(|l| (l.kind, l.first + usize::from(pos.y - l.area.y)))
    }

    pub fn scroll_at(&self, pos: Position) -> Option<Scroll> {
        at(&self.scrolls, pos)
    }

    pub fn pill_at(&self, pos: Position) -> Option<usize> {
        at(&self.pills, pos)
    }

    pub fn peer_at(&self, pos: Position) -> Option<usize> {
        at(&self.peers, pos)
    }

    pub fn card_at(&self, pos: Position) -> Option<usize> {
        at(&self.cards, pos)
    }

    pub fn button_at(&self, pos: Position) -> Option<Button> {
        at(&self.buttons, pos)
    }

    /// The web page named under `pos` by `on` (the view, or an overlay).
    pub fn link_at(&self, pos: Position, on: Option<Modal>) -> Option<&str> {
        text_at(&self.links, pos, on).map(String::as_str)
    }

    /// The key named under `pos` by `on` (the view, or an overlay).
    pub fn key_at(&self, pos: Position, on: Option<Modal>) -> Option<Press> {
        text_at(&self.keys, pos, on).copied()
    }

    pub fn setting_at(&self, pos: Position) -> Option<SettingHit> {
        at(&self.settings, pos)
    }

    /// Whether `pos` is outside the open overlay's box. False with no
    /// overlay recorded: nothing to be outside of.
    pub fn outside_modal(&self, pos: Position) -> bool {
        self.modal.is_some_and(|(area, _)| !area.contains(pos))
    }
}

/// Last recorded first, like `list_at`.
fn at<T: Copy>(items: &[(Rect, T)], pos: Position) -> Option<T> {
    items
        .iter()
        .rev()
        .find(|(area, _)| area.contains(pos))
        .map(|(_, item)| *item)
}

fn text_at<T>(items: &[TextHit<T>], pos: Position, on: Option<Modal>) -> Option<&T> {
    items
        .iter()
        .rev()
        .find(|hit| hit.on == on && hit.area.contains(pos))
        .map(|hit| &hit.target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_hit_answers_only_for_the_surface_that_drew_it() {
        let mut hits = Hits::default();
        let row = |y| Rect::new(0, y, 10, 1);
        let page = |url: &str| Mark::Page(url.to_string());
        let pos = Position::new(3, 3);
        let help = Some(Modal::Help);
        hits.text(None, row(3), page("view"));
        for y in [3, 9] {
            hits.text(help, row(y), Mark::Key(Press::ESC));
        }
        hits.text(None, Rect::new(3, 3, 0, 1), page("nothing drawn"));
        assert_eq!(hits.link_at(pos, None), Some("view"));
        assert_eq!(hits.link_at(pos, help), None);
        // The box covers the footer hint on row 3 and leaves the one below.
        hits.overlay(Rect::new(0, 0, 20, 5), Modal::Help);
        assert_eq!(hits.key_at(pos, help), None);
        assert_eq!(hits.key_at(Position::new(3, 9), help), Some(Press::ESC));
        hits.text(hits.drawn_on(), row(3), page("box"));
        assert_eq!(hits.link_at(pos, help), Some("box"));
        assert_eq!(hits.link_at(pos, None), Some("view"));
    }

    #[test]
    fn rows_map_through_the_first_drawn_index_and_past_the_end() {
        let mut hits = Hits::default();
        hits.list(Rect::new(2, 5, 20, 4), 7, ListKind::Feed);
        // Empty areas are not recorded at all.
        hits.list(Rect::new(0, 0, 0, 0), 0, ListKind::Watchlist);
        assert_eq!(hits.lists.len(), 1);
        assert_eq!(hits.list_at(Position::new(2, 5)), Some((ListKind::Feed, 7)));
        assert_eq!(
            hits.list_at(Position::new(21, 8)),
            Some((ListKind::Feed, 10))
        );
        assert_eq!(hits.list_at(Position::new(22, 8)), None);
        assert_eq!(hits.list_at(Position::new(2, 9)), None);
        assert_eq!(
            Hits::rows_area(Rect::new(1, 1, 10, 5), 1),
            Rect::new(1, 2, 10, 4)
        );
    }

    #[test]
    fn the_list_drawn_last_covers_the_one_under_it() {
        let mut hits = Hits::default();
        hits.list(Rect::new(0, 0, 40, 20), 0, ListKind::Feed);
        hits.list(Rect::new(10, 5, 10, 5), 2, ListKind::Categories);
        assert_eq!(
            hits.list_at(Position::new(12, 6)),
            Some((ListKind::Categories, 3))
        );
        assert_eq!(hits.list_at(Position::new(2, 6)), Some((ListKind::Feed, 6)));
    }

    #[test]
    fn a_click_is_outside_only_when_an_overlay_is_recorded() {
        let mut hits = Hits::default();
        assert!(!hits.outside_modal(Position::new(0, 0)));
        hits.modal = Some((Rect::new(10, 10, 20, 5), Modal::Help));
        assert!(hits.outside_modal(Position::new(0, 0)));
        assert!(!hits.outside_modal(Position::new(15, 12)));
    }
}
