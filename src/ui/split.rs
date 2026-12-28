use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};

use crate::app::{App, FeedKind, SplitLayout};
use crate::keymap::Action;
use crate::ui::{Hint, View, ViewId};
use crate::ui::{chart, desk, news, overview, table};

/// Below this body height the news strip is dropped and the table and the
/// chart share the row, so both keep usable space on tiny terminals.
const NEWS_MIN_BODY_HEIGHT: u16 = 16;

pub struct SplitView;

/// The footer with the arrows on the tickers, around the hint that leads to
/// the news. No settings hint: with the news marks key this line is the
/// widest in the app after the News one, it has to fit 110 columns, and the
/// help overlay lists s anyway.
macro_rules! ticker_hints {
    ($($news:expr)?) => {
        &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::fixed("tab/0-9", "view"),
            Hint::act(&[Action::Up, Action::Down], "select"),
            $($news,)?
            Hint::act(&[Action::PriceAlert], "alert"),
            Hint::act(&[Action::CycleLayout], "layout"),
            Hint::act(&[Action::CycleScope], "scope"),
            Hint::act(
                &[
                    Action::ChartStyle,
                    Action::ToggleSma,
                    Action::ToggleRsi,
                    Action::ToggleVolume,
                    Action::MaType,
                    Action::NewsMarkers,
                ],
                "chart",
            ),
            Hint::act(&[Action::NextPreset], "preset"),
            Hint::act(&[Action::FindTicker], "find"),
            Hint::act(&[Action::Help], "help"),
        ]
    };
}

/// The same with the arrows on the news.
macro_rules! news_hints {
    ($back:expr) => {
        &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::act(&[Action::Up, Action::Down], "story"),
            $back,
            Hint::act(&[Action::Card], "card"),
            Hint::act(&[Action::Open], "open"),
            Hint::act(&[Action::NextPreset], "preset"),
            Hint::act(&[Action::CycleScope], "scope"),
            Hint::fixed("esc", "back"),
            Hint::act(&[Action::Help], "help"),
        ]
    };
}

/// No news on screen: a short terminal, or no key.
const TICKER_HINTS: &[Hint] = ticker_hints!();
const DESK_HINTS: &[Hint] = ticker_hints!(Hint::act(&[Action::Left], "news"));
const DESK_NEWS_HINTS: &[Hint] = news_hints!(Hint::act(&[Action::Right], "tickers"));
/// In the layouts with the news under the tickers either key goes across.
const UNDER_HINTS: &[Hint] = ticker_hints!(Hint::act(&[Action::Left, Action::Right], "news"));
const UNDER_NEWS_HINTS: &[Hint] = news_hints!(Hint::act(&[Action::Left, Action::Right], "tickers"));

impl View for SplitView {
    fn id(&self) -> ViewId {
        ViewId::Split
    }

    fn title(&self) -> &'static str {
        "Split"
    }

    fn hints(&self) -> &'static [Hint] {
        TICKER_HINTS
    }

    fn hints_for(&self, app: &App) -> &'static [Hint] {
        match (app.split_news, app.on_desk()) {
            _ if !app.strip_drawn => TICKER_HINTS,
            (false, true) => DESK_HINTS,
            (false, false) => UNDER_HINTS,
            (true, true) => DESK_NEWS_HINTS,
            (true, false) => UNDER_NEWS_HINTS,
        }
    }

    /// The embedded news strip drives the same demand-driven fetch as the
    /// full News view, whichever pane the arrows are on.
    fn feed_shown(&self) -> Option<FeedKind> {
        Some(FeedKind::News)
    }

    fn has_chart_panel(&self) -> bool {
        true
    }

    /// The desk, the overview, or the chart layout: the full-width chart
    /// gets 70% of the height, with the watchlist and news strip sharing the
    /// remaining 30% below it.
    fn render(&self, f: &mut Frame, area: Rect, app: &mut App) {
        app.desk_fits = desk::fits(area);
        // A card the terminal has no room for any more must not be what the
        // next Esc closes.
        app.desk_card &= app.on_desk();
        match app.split_layout {
            SplitLayout::Desk => return desk::render_desk(f, area, app, app.now()),
            SplitLayout::Overview => return overview::render_overview(f, area, app, app.now()),
            SplitLayout::Chart => {}
        }
        let strip = area.height >= NEWS_MIN_BODY_HEIGHT;
        place_strip(app, strip);
        if !strip {
            let [left, right] =
                Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                    .areas(area);
            table::render_table(f, left, app);
            let buttons = chart::render_chart(f, right, app);
            app.hits.buttons.extend(buttons);
            return;
        }
        let [top, bottom] =
            Layout::vertical([Constraint::Percentage(70), Constraint::Percentage(30)]).areas(area);
        let buttons = chart::render_chart(f, top, app);
        app.hits.buttons.extend(buttons);
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .areas(bottom);
        table::render_table(f, left, app);
        news::render_panel(f, right, app);
    }
}

/// Each layout says whether this frame has room for the news, before it
/// draws the chart that marks the story under the cursor. Without a strip
/// the arrows go back to the tickers, and in a feed that got shorter the
/// cursor stays on a row.
pub(crate) fn place_strip(app: &mut App, drawn: bool) {
    app.strip_drawn = drawn && app.alphai_enabled;
    if !app.strip_drawn {
        app.leave_split_news();
    }
    if app.split_news
        && let Some(bundle) = app.feeds.get(&app.news_cache_key())
    {
        let last = bundle.articles.len().saturating_sub(1);
        app.news_selected = app.news_selected.min(last);
    }
}
