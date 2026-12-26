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

impl View for SplitView {
    fn id(&self) -> ViewId {
        ViewId::Split
    }

    fn title(&self) -> &'static str {
        "Split"
    }

    fn hints(&self) -> &'static [Hint] {
        const HINTS: &[Hint] = &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::fixed("tab/0-9", "view"),
            Hint::act(&[Action::Up, Action::Down], "select"),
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
            // No settings hint: with the news marks key this line is the
            // widest in the app after the News one, it has to fit 110
            // columns, and the help overlay lists s anyway.
            Hint::act(&[Action::Help], "help"),
        ];
        HINTS
    }

    /// The embedded news strip drives the same demand-driven fetch as the
    /// full News view; jk still navigate the watchlist, not the strip.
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
        match app.split_layout {
            SplitLayout::Desk => return desk::render_desk(f, area, app, app.now()),
            SplitLayout::Overview => return overview::render_overview(f, area, app, app.now()),
            SplitLayout::Chart => {}
        }
        if area.height < NEWS_MIN_BODY_HEIGHT {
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
