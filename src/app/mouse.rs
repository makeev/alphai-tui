//! Clicks and the wheel, resolved against what the last frame drew
//! (`ui::hits`). The mouse never does anything a key cannot, and nothing
//! that costs a request: the wheel moves within the rows a feed has
//! loaded and never pages it (an inertial trackpad flick would queue
//! pages by the handful), and the chart ignores it altogether (a preset
//! switch refetches every ticker).

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::{App, ArticleOverlay, HelpOverlay, PromptKind, open_url, with_utm};
use crate::alphai::radar::Evidence;
use crate::alphai::{self, Article};
use crate::keymap::Action;
use crate::portfolio;
use crate::ui;
use crate::ui::article::Pages;
use crate::ui::hits::{Button, ListKind, Modal, Press, Scroll};

/// Lines a wheel notch moves a text pane; lists move one row.
const TEXT_STEP: u16 = 3;

/// How soon a click on the same cell is the second half of a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// `url` as the browser gets it, if it is one a browser opens.
pub(crate) fn web_page(url: &str) -> Option<String> {
    let web = url.starts_with("https://") || url.starts_with("http://");
    web.then(|| with_utm(url))
}

impl App {
    /// Returns true when the event changed something worth a frame. Mouse
    /// motion arrives as a stream and changes nothing, so it must not
    /// schedule frames.
    pub(crate) fn handle_mouse(&mut self, m: MouseEvent) -> bool {
        if !self.mouse {
            return false;
        }
        let pos = Position::new(m.column, m.row);
        if self
            .hits
            .alert_banner
            .is_some_and(|area| area.contains(pos))
        {
            return false;
        }
        match m.kind {
            MouseEventKind::ScrollUp => self.wheel(pos, -1),
            MouseEventKind::ScrollDown => self.wheel(pos, 1),
            MouseEventKind::Down(MouseButton::Left) => self.click(pos),
            _ => false,
        }
    }

    /// M: hand the mouse to the terminal and back. With it captured the
    /// terminal cannot select text, which is the one thing a reader may
    /// want it for; the notice says how to get it back.
    pub(crate) fn toggle_mouse(&mut self) {
        self.mouse = !self.mouse;
        let text = if self.mouse {
            "Mouse on: click and scroll the views (M hands it back to the terminal)"
        } else {
            "Mouse off: the terminal selects text again (M turns it back on)"
        };
        self.notice = Some((text.into(), Instant::now()));
    }

    /// `dir` is -1 for a notch away from the reader (up), 1 towards.
    fn wheel(&mut self, pos: Position, dir: i16) -> bool {
        let text = |scroll: u16| scroll.saturating_add_signed(dir * TEXT_STEP as i16);
        // An overlay takes the wheel wherever the pointer is, the way it
        // takes every key.
        if self.prompt.open {
            return false;
        }
        if self.ticker_search.open {
            let code = if dir < 0 { KeyCode::Up } else { KeyCode::Down };
            self.handle_ticker_search_key(KeyEvent::from(code));
            return true;
        }
        if self.settings.open {
            if self.settings.editing {
                return false;
            }
            let last = super::settings_rows().len() - 1;
            self.settings.cursor = step(self.settings.cursor, dir, last);
            return true;
        }
        if self.article_overlay.open {
            self.article_overlay.scroll = text(self.article_overlay.scroll);
            return true;
        }
        if let Some(card) = &mut self.calendar_overlay {
            card.scroll = text(card.scroll);
            return true;
        }
        if self.help.open {
            self.help.scroll = text(self.help.scroll);
            return true;
        }
        if self.category_picker.open {
            let last = crate::category::ALL.len() - 1;
            self.category_picker.cursor = step(self.category_picker.cursor, dir, last);
            return true;
        }
        if let Some(kind) = self.hits.scroll_at(pos) {
            match kind {
                Scroll::Brief => self.brief.scroll = text(self.brief.scroll),
                Scroll::Card => self.card_scroll = text(self.card_scroll),
                Scroll::TopStory => self.top_story.scroll = text(self.top_story.scroll),
                Scroll::Earnings => self.earnings_scroll = text(self.earnings_scroll),
            }
            return true;
        }
        if let Some((kind, _)) = self.hits.list_at(pos) {
            return match kind {
                ListKind::Watchlist => self.move_watchlist(dir.into()),
                ListKind::NewsStrip if !self.split_news => self.strip.step(dir > 0),
                ListKind::Feed | ListKind::NewsStrip => {
                    // Within the loaded rows only: paging stays on the key.
                    let len = self.visible_articles().map_or(0, <[_]>::len);
                    let next = step(self.news_selected, dir, len.saturating_sub(1));
                    if len == 0 || next == self.news_selected {
                        return false;
                    }
                    self.news_selected = next;
                    self.card_scroll = 0;
                    true
                }
                ListKind::Portfolio => {
                    let before = self.portfolio_selected;
                    self.move_portfolio(dir.into());
                    before != self.portfolio_selected
                }
                ListKind::Calendar => {
                    self.move_calendar(dir.into());
                    true
                }
                ListKind::People => {
                    let before = self.insider_person;
                    self.move_insider_person(dir.into());
                    before != self.insider_person
                }
                ListKind::Brief => {
                    self.brief.step(dir.into());
                    true
                }
                ListKind::Radar => {
                    let before = self.radar_row();
                    self.move_radar(dir.into());
                    before != self.radar_row()
                }
                ListKind::Categories | ListKind::TickerSearch => false,
            };
        }
        if self.hits.card_at(pos).is_some() {
            if self.in_brief() {
                self.brief.step(dir.into());
                return true;
            }
            return self.move_watchlist(dir.into());
        }
        false
    }

    /// A click on a title pill, a keycap or a footer hint: what its key
    /// does, or the value the pill names.
    fn press(&mut self, button: Button) {
        match button {
            Button::InsiderFilter(filter) => self.set_insider_decision(filter),
            Button::InsiderPeople(people) => self.insider_people = people,
            Button::Score(delta) => self.adjust_min_score(delta),
            Button::Key(action) => {
                // A click never quits, whatever a remap put on the hint.
                if action != Action::Quit {
                    self.run_action(action);
                }
            }
            Button::Preset(idx) => {
                if let Some(&(range, interval)) = self.chart.presets.get(idx) {
                    self.set_window(range, interval);
                }
            }
            Button::NewsScope(scope) => self.set_news_scope(scope),
            Button::NewsLayout(layout) => self.set_news_layout(layout),
            Button::CalendarFilter(filter) => self.calendar_filter = filter,
            Button::InsiderWindow(window) => self.insider_chart = window,
            Button::SummaryLayout(layout) => self.summary_layout = layout,
            Button::SummaryOrder(order) => self.summary_order = order,
            Button::SplitLayout(layout) => self.set_split_layout(layout),
            Button::RadarScope(scope) => self.set_radar_scope(scope),
            Button::RadarWindow(window) => self.radar_window = window,
        }
    }

    /// The pages a card links: Enter's, chosen by the view and `[news]
    /// news_open`, and both of the ones it chooses from.
    pub(crate) fn article_pages(&self, a: &Article) -> Pages {
        Pages {
            enter: web_page(&self.article_url(a)),
            alphai: a.alphai_url().as_deref().and_then(web_page),
            original: web_page(&a.original.url),
        }
    }

    /// The same for a story behind a Radar reading, which Enter reaches in
    /// the News view.
    pub(crate) fn story_pages(&self, story: &Evidence) -> Pages {
        let alphai = alphai::article_url_for(&story.uid, &story.title, story.time_published)
            .as_deref()
            .and_then(web_page);
        let original = web_page(&story.url);
        let first = if self.config.news_open_original() {
            &original
        } else {
            &alphai
        };
        Pages {
            enter: first.clone().or_else(|| original.clone()),
            alphai,
            original,
        }
    }

    /// The overlay that takes the keys, in the order `handle_key` asks.
    fn top_modal(&self) -> Option<Modal> {
        if self.prompt.open {
            Some(Modal::Prompt)
        } else if self.ticker_search.open {
            Some(Modal::TickerSearch)
        } else if self.settings.open {
            Some(Modal::Settings)
        } else if self.article_overlay.open {
            Some(Modal::Article)
        } else if self.calendar_overlay.is_some() {
            Some(Modal::Calendar)
        } else if self.help.open {
            Some(Modal::Help)
        } else if self.category_picker.open {
            Some(Modal::Categories)
        } else {
            None
        }
    }

    /// A click on a key named in the text: the key goes to the overlay that
    /// named it, never through `handle_key`, where Esc quits once the
    /// overlay is gone.
    fn press_named(&mut self, on: Option<Modal>, press: Press) -> bool {
        let key = match (press, on) {
            (Press::Action(action), None) => {
                self.press(Button::Key(action));
                return true;
            }
            (Press::View(idx), None) => {
                self.switch_view(idx);
                return true;
            }
            (Press::Older, None) => {
                let last = self.visible_articles().map_or(0, <[_]>::len).max(1) - 1;
                if last != self.news_selected {
                    self.news_selected = last;
                    self.card_scroll = 0;
                }
                self.request_more_articles();
                return true;
            }
            (Press::Key(key), Some(_)) => key,
            (Press::Action(action), Some(_)) => match self.keymap.key(action) {
                Some(key) => key,
                None => return false,
            },
            _ => return false,
        };
        // The overlays report a quit key to the runtime; no click is one.
        match on.expect("the view's presses returned above") {
            Modal::Prompt => {
                // An empty line (or a zero) forgets the holding, and no
                // click takes away what is saved: that one stays a key.
                if key.code == KeyCode::Enter
                    && self.prompt.kind == PromptKind::Position
                    && matches!(
                        portfolio::parse_entry(&self.prompt.input, &self.prompt.target),
                        Ok(portfolio::Entry::Clear { .. })
                    )
                {
                    self.prompt.error = Some("press Enter to clear the holding".into());
                    return true;
                }
                self.handle_prompt_key(key)
            }
            Modal::TickerSearch => self.handle_ticker_search_key(key),
            Modal::Settings => self.handle_settings_key(key),
            Modal::Article => self.handle_overlay_key(key),
            Modal::Calendar => self.handle_calendar_card_key(key),
            Modal::Help => self.handle_help_key(key),
            Modal::Categories => self.handle_category_key(key),
        };
        true
    }

    /// A click on a Settings row puts the cursor there and, on the row's
    /// value, presses the key that changes it. Text being typed in another
    /// row is kept the way Enter keeps it; in the clicked row it goes on.
    fn click_setting(&mut self, pos: Position) -> bool {
        let Some((row, key)) = self.hits.setting_at(pos) else {
            return false;
        };
        if self.settings.editing {
            if row == self.settings.cursor {
                return false;
            }
            self.handle_settings_key(KeyEvent::from(KeyCode::Enter));
        }
        self.settings.cursor = row;
        if let Some(code) = key {
            self.handle_settings_key(KeyEvent::from(code));
        }
        true
    }

    /// A second click on the row under the cursor: what Enter or v does
    /// there. Feeds and the calendar open the card (v), which stays in the
    /// app; the lists without one follow Enter.
    fn open_again(&mut self, action: Action) -> bool {
        self.run_action(action);
        true
    }

    /// The second click on a story of the Split news. Unlike the key it
    /// never closes a card: the one on the desk follows the first click.
    fn open_strip_story(&mut self) -> bool {
        !self.desk_card && self.open_again(Action::Card)
    }

    fn click(&mut self, pos: Position) -> bool {
        let top = self.top_modal();
        let again = self.strip_click.take().is_some_and(|(at, when)| {
            at == pos && when.elapsed() < DOUBLE_CLICK && self.split_news && top.is_none()
        });
        if again {
            return self.open_strip_story();
        }
        if let Some(press) = self.hits.key_at(pos, top) {
            return self.press_named(top, press);
        }
        if let Some(url) = self.hits.link_at(pos, top) {
            open_url(url);
            // The browser has it; nothing changed on this screen.
            return false;
        }
        match top {
            // A text form keeps what was typed: a click on the terminal to
            // focus it lands here too, and must not throw the line away.
            Some(Modal::Prompt) => return false,
            Some(Modal::Settings) => return self.click_setting(pos),
            Some(Modal::TickerSearch) => {
                if let Some((ListKind::TickerSearch, row)) = self.hits.list_at(pos) {
                    let matches = self.ticker_matches();
                    if let Some(&idx) = matches.get(row) {
                        self.ticker_search.selected = Some(idx);
                        self.handle_ticker_search_key(KeyEvent::from(KeyCode::Enter));
                        return true;
                    }
                }
                return false;
            }
            // The reading overlays close on a click outside their box, like
            // Esc; a click inside is a reader steadying the page.
            Some(modal @ (Modal::Article | Modal::Calendar | Modal::Help)) => {
                if !self.hits.outside_modal(pos) {
                    return false;
                }
                match modal {
                    Modal::Article => self.article_overlay = ArticleOverlay::default(),
                    Modal::Calendar => self.calendar_overlay = None,
                    _ => self.help = HelpOverlay::default(),
                }
                return true;
            }
            Some(Modal::Categories) => {
                if let Some((ListKind::Categories, row)) = self.hits.list_at(pos)
                    && row < crate::category::ALL.len()
                {
                    self.category_picker.cursor = row;
                    self.category_picker.draft.toggle(row);
                    return true;
                }
                return false;
            }
            None => {}
        }
        if let Some(idx) = self.hits.pill_at(pos) {
            self.switch_view(idx);
            return true;
        }
        if let Some(button) = self.hits.button_at(pos) {
            self.press(button);
            return true;
        }
        if self.in_brief()
            && let Some(idx) = self.hits.card_at(pos)
        {
            self.choose_brief_card(idx);
            return true;
        }
        if let Some(idx) = self
            .hits
            .peer_at(pos)
            .or_else(|| self.hits.card_at(pos))
            .filter(|&idx| idx < self.symbols.len())
        {
            self.choose_watchlist_row(idx);
            return true;
        }
        let Some((kind, row)) = self.hits.list_at(pos) else {
            return false;
        };
        match kind {
            ListKind::Watchlist => {
                if row >= self.symbols.len() {
                    return false;
                }
                self.choose_watchlist_row(row);
                true
            }
            ListKind::Feed => {
                let len = self.visible_articles().map_or(0, <[_]>::len);
                if row >= len {
                    return false;
                }
                if row == self.news_selected {
                    return self.open_again(Action::Card);
                }
                self.news_selected = row;
                self.card_scroll = 0;
                true
            }
            ListKind::People => {
                if row >= self.insider_people_list().len() {
                    return false;
                }
                if row == self.insider_person {
                    return self.open_again(Action::Open);
                }
                self.insider_person = row;
                true
            }
            ListKind::Brief => {
                self.brief.select(row);
                true
            }
            ListKind::Radar => {
                let rows = self.radar_slot().map_or(0, |s| s.data.results.len());
                if row >= rows {
                    return false;
                }
                if self.radar_row() == Some(row) {
                    return self.open_again(Action::Open);
                }
                self.choose_radar_row(row);
                true
            }
            ListKind::NewsStrip => {
                // The first click brings the arrows to the story, and the
                // chart to its bar; the second opens the card, like in the
                // other feeds.
                let key = self.news_cache_key();
                let len = self.feeds.get(&key).map_or(0, |b| b.articles.len());
                if row >= len {
                    return false;
                }
                if self.split_news && row == self.news_selected {
                    return self.open_strip_story();
                }
                self.focus_story(row);
                self.strip_click = Some((pos, Instant::now()));
                true
            }
            // Neither Enter nor v does anything in the Portfolio, so a
            // second click has nothing to follow; p is in its corner.
            ListKind::Portfolio => {
                if row >= self.positions.len() {
                    return false;
                }
                let delta = row as isize - self.portfolio_selected as isize;
                self.move_portfolio(delta);
                true
            }
            ListKind::Calendar => {
                let Some(Some(index)) = self.hits.calendar_rows.get(row).copied() else {
                    return false;
                };
                let rows = ui::calendar::agenda(self, self.now());
                if self.calendar_selection.resolve(&rows) == Some(index) {
                    return self.open_again(Action::Card);
                }
                self.choose_calendar_row(&rows, index);
                true
            }
            ListKind::Categories | ListKind::TickerSearch => false,
        }
    }
}

/// `at` moved `dir` steps, held within `0..=last`.
fn step(at: usize, dir: i16, last: usize) -> usize {
    if dir < 0 {
        at.saturating_sub(1)
    } else {
        (at + 1).min(last)
    }
}
