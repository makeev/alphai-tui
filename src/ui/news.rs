use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::alphai::{self, Article};
use crate::app::{App, FeedKind, NewsLayout, NewsScope, StripScroll};
use crate::category::{self, Categories};
use crate::keymap::Action;
use crate::theme::Theme;
use crate::ui::article::{self, Card};
use crate::ui::hits::{Button, ListKind, Modal, Press, Scroll};
use crate::ui::keycap::{self, Pills, Title};
use crate::ui::marked::{self, Mark, Marked, centered_x, record_lines};
use crate::ui::{Hint, View, ViewId, wrap_text};

/// Below this width the Side layout drops the card pane so the list keeps
/// readable columns; v still opens the fullscreen card.
const SIDE_CARD_MIN_WIDTH: u16 = 90;

/// The Chart layout needs this much width for three panes (a chart under
/// ~65 columns shows too few candles to place a story on); narrower, it
/// reads as Side.
const CHART_LAYOUT_MIN_WIDTH: u16 = 120;

/// Rows the list keeps under the chart before the chart gives way. The
/// chart itself wants `CHART_MIN_HEIGHT` for a readable price axis.
const CHART_LIST_MIN_HEIGHT: u16 = 6;
const CHART_MIN_HEIGHT: u16 = 10;

pub struct NewsView;

impl View for NewsView {
    fn id(&self) -> ViewId {
        ViewId::News
    }

    fn title(&self) -> &'static str {
        "News"
    }

    fn hints(&self) -> &'static [Hint] {
        const HINTS: &[Hint] = &[
            Hint::act(&[Action::Quit], "quit"),
            Hint::act(&[Action::Up, Action::Down], "row"),
            Hint::act(&[Action::Left, Action::Right], "ticker"),
            Hint::act(&[Action::PriceAlert], "alert"),
            Hint::act(&[Action::Open], "open"),
            Hint::act(&[Action::Card], "card"),
            // The scope, score, categories and layout keys usually sit in
            // the list's title, and the footer then leaves them out; a
            // title too narrow for one of them hands its hint back here.
            Hint::act(&[Action::CycleScope], "scope"),
            Hint::act(&[Action::ScoreUp, Action::ScoreDown], "score"),
            Hint::act(&[Action::Categories], "category"),
            Hint::act(&[Action::CycleLayout], "layout"),
            // No settings or refresh hint: the widest footer of the app, it
            // must fit 110 columns and the help overlay lists s and r anyway.
            Hint::act(&[Action::Help], "help"),
        ];
        HINTS
    }

    fn feed_shown(&self) -> Option<FeedKind> {
        Some(FeedKind::News)
    }

    fn navigates_articles(&self) -> bool {
        true
    }

    fn render(&self, f: &mut Frame, area: Rect, app: &mut App) {
        let key = app.news_cache_key();
        let scope = app.news_scope;
        let symbol = app.selected_symbol().to_string();
        let label = scope.label(&symbol).to_string();
        // The title is fitted to the pane it ends up on: the whole view
        // while loading, the list's own column once there are rows.
        let theme = app.theme;
        let title = NewsTitle::of(app, &symbol, true);
        let titled = |pane: Rect| title.panel(pane, &theme);
        let (block, gate_buttons) = titled(area);

        // Loading or failed, the scope and layout pills still answer: a
        // scope that has nothing yet must not trap the mouse in it.
        if render_gate(f, area, &block, app, &key) {
            app.hits.buttons.extend(gate_buttons);
            return;
        }
        let bundle = &app.feeds[&key];

        let [head, main] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(3)]).areas(area);

        // The Events scope fetches no rollup of its own; the ticker's news
        // feed carries one when it is loaded.
        let sentiment = match scope {
            NewsScope::Events => app.feeds.get(&symbol).and_then(|b| b.sentiment()),
            _ => bundle.sentiment(),
        };
        let over = head_line(app, sentiment);
        f.render_widget(&over.line, head);
        over.record(&mut app.hits, head.x, head.y, head);

        if bundle.articles.is_empty() {
            let msg = empty_feed_message(app, scope, &label);
            let (block, buttons) = titled(main);
            app.hits.buttons.extend(buttons);
            f.render_widget(
                Paragraph::new(Line::from(msg).style(app.theme.subtle())).block(block),
                main,
            );
            return;
        }

        // List and card side by side (x cycles to chart-over-list, then to
        // list over card); a terminal too narrow for two readable panes drops
        // the card, v still opens the fullscreen one. The side list drops the
        // novelty column; the card carries it in its meta.
        // A ticker opened from the Radar may have no price here, and its
        // chart would never load.
        let layout = match app.news_layout {
            NewsLayout::Chart if !app.is_polled(app.selected_symbol()) => NewsLayout::Side,
            layout => layout,
        };
        let panes = panes(layout, scope, main);
        // v in the chart layout reads in place instead of over the screen:
        // the chart stays on top, the card takes the list's room and the
        // card's width below it. The overlay state (open, scroll, the keys it
        // takes) is the same one the fullscreen card uses; `inline` tells
        // `ui::draw` not to paint that one on top.
        if app.article_overlay.open && matches!(panes, NewsPanes::Chart { .. }) {
            let chart_h = (main.height * 40 / 100)
                .max(CHART_MIN_HEIGHT)
                .min(main.height.saturating_sub(CHART_LIST_MIN_HEIGHT));
            let [chart, card] =
                Layout::vertical([Constraint::Length(chart_h), Constraint::Min(0)]).areas(main);
            let buttons = crate::ui::chart::render_price_chart(f, chart, app);
            app.hits.buttons.extend(buttons);
            let selected = bundle
                .articles
                .get(app.news_selected.min(bundle.articles.len() - 1));
            let uid = selected.map(|a| a.original.uid.clone()).unwrap_or_default();
            let mut scroll = app.article_overlay.scroll;
            let theme = app.theme;
            let shown = selected.map(|article| Card {
                article,
                symbol: &symbol,
                earnings: app.find_earnings_by_uid(&uid),
                extra: None,
                pages: app.article_pages(article),
            });
            let drawn = article::render_reading(f, card, shown, &mut scroll, &theme);
            app.article_overlay.scroll = scroll;
            app.article_overlay.inline = true;
            // The in-place read is the overlay for the mouse too: the
            // wheel scrolls it and a click above it (on the chart) closes.
            app.hits.overlay(card, Modal::Article);
            drawn.record(&mut app.hits);
            return;
        }
        let (list_area, card_area, full) = match panes {
            NewsPanes::List => (main, None, false),
            NewsPanes::Side { list, card } => (list, Some(card), false),
            NewsPanes::Stacked { list, card } => (list, Some(card), true),
            NewsPanes::Chart { chart, list, card } => {
                // Prices come from the poller, marks from this very bundle:
                // the chart costs no request of its own.
                let buttons = crate::ui::chart::render_price_chart(f, chart, app);
                app.hits.buttons.extend(buttons);
                (list, Some(card), false)
            }
        };

        let (mut block, buttons) = titled(list_area);
        app.hits.buttons.extend(buttons);
        let at_edge = app.news_selected + 1 >= bundle.articles.len();
        if let Some(hint) = feed_bottom_hint(
            bundle.gated,
            bundle.page_error.as_deref(),
            bundle.next_cursor.is_some(),
            app.is_loading(&key),
            at_edge,
            &theme,
        ) {
            block = block.title_bottom(hint.line.clone());
            hint.record_title(
                &mut app.hits,
                list_area,
                list_area.bottom().saturating_sub(1),
            );
        }

        let now = Utc::now();
        let widths = article_widths(
            scope,
            full,
            category_width(&bundle.articles, scope, &symbol),
        );
        let ctx = RowCtx {
            scope,
            symbol: &symbol,
            now,
            full,
            theme: &theme,
            title_w: title_width(&widths, list_area.width, true),
        };
        let rows: Vec<Row> = bundle
            .articles
            .iter()
            .map(|a| article_row(a, &ctx, app.is_unseen(&key, a)))
            .collect();

        let rows_area = block.inner(list_area);
        let table = Table::new(rows, widths)
            .block(block)
            .row_highlight_style(theme.selected())
            .highlight_symbol("▶ ");
        app.news_selected = app.news_selected.min(bundle.articles.len() - 1);
        app.news_table_state.select(Some(app.news_selected));
        f.render_stateful_widget(table, list_area, &mut app.news_table_state);
        app.hits
            .list(rows_area, app.news_table_state.offset(), ListKind::Feed);

        if let Some(card_area) = card_area {
            // The read comes from the cache the Earnings view fills; the
            // card itself never fetches, so moving down the list is free.
            let selected = bundle.articles.get(app.news_selected);
            let uid = selected.map(|a| a.original.uid.clone()).unwrap_or_default();
            let mut scroll = app.card_scroll;
            let shown = selected.map(|article| Card {
                article,
                symbol: &symbol,
                earnings: app.find_earnings_by_uid(&uid),
                extra: None,
                pages: app.article_pages(article),
            });
            let hint = [
                ("pgup/pgdn", "scroll", None),
                ("v", "expand", Some(Press::Action(Action::Card))),
            ];
            let drawn = article::render_pane(f, card_area, shown, &hint, &mut scroll, &theme);
            drawn.record(&mut app.hits);
            app.card_scroll = scroll;
            app.hits.scrolls.push((card_area, Scroll::Card));
        }
    }
}

/// Where the News view's panes go.
enum NewsPanes {
    List,
    Side { list: Rect, card: Rect },
    Stacked { list: Rect, card: Rect },
    Chart { chart: Rect, list: Rect, card: Rect },
}

/// The panes for `layout` in `main`, degrading on small terminals: the
/// Chart layout first drops its chart (outside the ticker scope, too
/// narrow, too short), then the Side one its card.
fn panes(layout: NewsLayout, scope: NewsScope, main: Rect) -> NewsPanes {
    let side = |main: Rect| {
        if main.width < SIDE_CARD_MIN_WIDTH {
            return NewsPanes::List;
        }
        let [list, card] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(main);
        NewsPanes::Side { list, card }
    };
    match layout {
        NewsLayout::Side => side(main),
        NewsLayout::Stacked => {
            let [list, card] =
                Layout::vertical([Constraint::Min(3), Constraint::Percentage(45)]).areas(main);
            NewsPanes::Stacked { list, card }
        }
        NewsLayout::Chart => {
            let fits = scope.is_ticker()
                && main.width >= CHART_LAYOUT_MIN_WIDTH
                && main.height >= CHART_MIN_HEIGHT + CHART_LIST_MIN_HEIGHT;
            match side(main) {
                NewsPanes::Side { list: left, card } if fits => {
                    let chart_h = (left.height * 45 / 100)
                        .max(CHART_MIN_HEIGHT)
                        .min(left.height - CHART_LIST_MIN_HEIGHT);
                    let [chart, list] =
                        Layout::vertical([Constraint::Length(chart_h), Constraint::Min(0)])
                            .areas(left);
                    NewsPanes::Chart { chart, list, card }
                }
                other => other,
            }
        }
    }
}

/// Bottom-border status of a paginated feed list: the archive upsell, a
/// non-destructive page error, the in-flight spinner, or the load-more hint.
/// The hint lights up when the selection sits on the last row, i.e. one
/// keypress away from actually loading.
pub(crate) fn feed_bottom_hint(
    gated: bool,
    page_error: Option<&str>,
    has_more: bool,
    loading: bool,
    at_edge: bool,
    theme: &Theme,
) -> Option<Marked> {
    let warn = Style::new().fg(theme.warn);
    if gated {
        let text = format!(" {} ", crate::alphai::ARCHIVE_GATE_MSG);
        return Some(Marked::copy(&text, warn, theme));
    }
    if let Some(e) = page_error {
        return Some(
            Line::from(format!(" {e} "))
                .style(Style::new().fg(theme.error))
                .into(),
        );
    }
    if loading {
        return Some(Line::from(" loading… ").style(theme.subtle()).into());
    }
    if !has_more {
        return None;
    }
    let style = if at_edge {
        Style::new().fg(theme.accent)
    } else {
        theme.subtle()
    };
    let mut hint = Marked::default();
    hint.push(" ", style);
    hint.push_marked("↓ load older articles", style, Mark::Key(Press::Older));
    hint.push(" ", style);
    Some(hint)
}

/// What a news list's title shows: the scope among the four, the score
/// between its keys and the categories (where the scope filters), and in
/// the News view the layout. Every choice names its key and takes a click.
struct NewsTitle<'a> {
    scope: NewsScope,
    symbol: &'a str,
    min_score: u8,
    categories: Categories,
    /// The layout switch: the News view only, the Split strip has none.
    layout: Option<NewsLayout>,
    /// The arrows are on this list: always in the News view.
    active: bool,
    keys: NewsKeys,
}

struct NewsKeys {
    scope: String,
    layout: String,
    categories: String,
    score: (String, String),
}

impl NewsTitle<'_> {
    fn of<'a>(app: &App, symbol: &'a str, layout: bool) -> NewsTitle<'a> {
        NewsTitle {
            scope: app.news_scope,
            symbol,
            min_score: app.news_min_score,
            categories: app.news_categories,
            layout: layout.then_some(app.news_layout),
            active: layout || app.split_news,
            keys: NewsKeys {
                scope: app.keymap.labels(&[Action::CycleScope]),
                layout: app.keymap.labels(&[Action::CycleLayout]),
                categories: app.keymap.labels(&[Action::Categories]),
                score: keycap::score_keys(app),
            },
        }
    }

    /// The panel on `area` with the widest title forms that fit it, and
    /// the cells of their pills.
    fn panel(&self, area: Rect, theme: &Theme) -> (Block<'static>, Vec<(Rect, Button)>) {
        let (left, right) = self.fitted(area.width, theme);
        keycap::panel(theme, area, left, right, self.active)
    }

    /// Wide to narrow: the whole scope row before the layout row shrinks,
    /// the categories' key before the scopes collapse to the current one,
    /// and the plain text of old where no key fits.
    fn fitted(&self, width: u16, theme: &Theme) -> (Title, Option<Title>) {
        let forms = [
            (self.left(true, true, true, theme), self.right(true, theme)),
            (self.left(true, true, true, theme), self.right(false, theme)),
            (
                self.left(false, true, true, theme),
                self.right(false, theme),
            ),
            (
                self.left(false, false, true, theme),
                self.right(false, theme),
            ),
            (self.left(false, false, true, theme), None),
            (self.left(false, false, false, theme), None),
        ];
        keycap::fit(width, forms).unwrap_or_else(|| (self.plain(theme), None))
    }

    fn scope_label(&self, scope: NewsScope, alone: bool) -> String {
        match scope {
            NewsScope::Ticker => self.symbol.to_string(),
            NewsScope::Events if alone => format!("{} events", self.symbol),
            NewsScope::Events => "events".to_string(),
            NewsScope::Market => "market".to_string(),
            NewsScope::Trending => "trending".to_string(),
        }
    }

    /// The left title: every scope or only the current one, the
    /// categories' key or only a picked filter's name, the score between
    /// its keys or as text.
    fn left(&self, all_scopes: bool, category_key: bool, stepper: bool, theme: &Theme) -> Title {
        let heading = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(" News ", heading)];
        let mut pills = Pills::new();
        let cycle = Some(Button::Key(Action::CycleScope));
        if self.keys.scope.is_empty() {
            spans.push(Span::styled("· ", theme.faint()));
        } else {
            keycap::push_keycap(&mut spans, &mut pills, &self.keys.scope, cycle, theme);
        }
        if all_scopes {
            let choices = [
                NewsScope::Ticker,
                NewsScope::Events,
                NewsScope::Market,
                NewsScope::Trending,
            ]
            .map(|s| {
                (
                    self.scope_label(s, false),
                    Button::NewsScope(s),
                    s == self.scope,
                )
            });
            keycap::push_choices(&mut spans, &mut pills, choices, theme);
        } else {
            let label = format!(" {} ", self.scope_label(self.scope, true));
            keycap::push_pill(
                &mut spans,
                &mut pills,
                label,
                keycap::lit_style(theme),
                cycle,
            );
        }
        // The score is a value, not a choice: body text, so the heading
        // and the lit scope stay the only accents in the title.
        let value = Style::new().fg(theme.text);
        // Events and Trending take no score and no categories.
        if matches!(self.scope, NewsScope::Ticker | NewsScope::Market) {
            spans.push(Span::styled("· ", theme.faint()));
            if stepper {
                let keys = (self.keys.score.0.as_str(), self.keys.score.1.as_str());
                keycap::push_score_stepper(
                    &mut spans,
                    &mut pills,
                    self.min_score,
                    keys,
                    value,
                    theme,
                );
                spans.push(Span::raw(" "));
            } else {
                spans.push(Span::styled(format!("score {}+ ", self.min_score), value));
            }
            let picked = self.categories.label();
            if category_key && !self.keys.categories.is_empty() {
                spans.push(Span::styled("· ", theme.faint()));
                let open = Some(Button::Key(Action::Categories));
                let key = &self.keys.categories;
                keycap::push_keycap(&mut spans, &mut pills, key, open, theme);
                let (label, style) = match picked {
                    Some(picked) => (picked, keycap::lit_style(theme)),
                    None => ("all categories".to_string(), theme.subtle()),
                };
                keycap::push_pill(&mut spans, &mut pills, format!(" {label} "), style, open);
            } else if let Some(picked) = picked {
                spans.push(Span::styled(format!("· {picked} "), heading));
            }
        }
        (Line::from(spans), pills)
    }

    fn right(&self, all_layouts: bool, theme: &Theme) -> Option<Title> {
        let current = self.layout?;
        let mut spans = vec![Span::raw(" ")];
        let mut pills = Pills::new();
        let cycle = Some(Button::Key(Action::CycleLayout));
        if !self.keys.layout.is_empty() {
            keycap::push_keycap(&mut spans, &mut pills, &self.keys.layout, cycle, theme);
        }
        if all_layouts {
            let choices = NewsLayout::ALL
                .map(|l| (l.name().to_string(), Button::NewsLayout(l), l == current));
            keycap::push_choices(&mut spans, &mut pills, choices, theme);
        } else {
            let label = format!(" {} ", current.name());
            keycap::push_pill(
                &mut spans,
                &mut pills,
                label,
                keycap::lit_style(theme),
                cycle,
            );
        }
        Some((Line::from(spans), pills))
    }

    /// The title before keys were drawn: where nothing else fits.
    fn plain(&self, theme: &Theme) -> Title {
        let label = self.scope.label(self.symbol);
        let score = self.min_score;
        let text = match (self.scope, self.categories.label()) {
            (NewsScope::Trending, _) => format!(" News · {label} "),
            (NewsScope::Events, _) => format!(" Events · {label} "),
            (_, Some(picked)) => format!(" News · {label} · score {score}+ · {picked} "),
            (_, None) => format!(" News · {label} · score {score}+ "),
        };
        (theme.heading(text), Pills::new())
    }
}

/// What an empty list says: which filters emptied it and the keys that
/// loosen them.
fn empty_feed_message(app: &App, scope: NewsScope, label: &str) -> String {
    let (min_score, categories) = (app.news_min_score, app.news_categories);
    if scope == NewsScope::Trending {
        return "no trending stories right now".to_string();
    }
    if scope == NewsScope::Events {
        return format!("no corporate events for {label} in the archive yet");
    }
    let mut filters = Vec::new();
    let mut keys = Vec::new();
    if min_score > 1 {
        filters.push(format!("score {min_score}+"));
        if let Some(key) = keycap::key_word(app, Action::ScoreDown) {
            keys.push(format!("{key} lowers the score"));
        }
    }
    if let Some(picked) = categories.label() {
        filters.push(picked);
        if let Some(key) = keycap::key_word(app, Action::Categories) {
            keys.push(format!("{key} changes the categories"));
        }
    }
    match (filters.is_empty(), keys.is_empty()) {
        (true, _) => format!("no recent news for {label}"),
        (false, true) => format!("no recent news for {label} with {}", filters.join(" · ")),
        (false, false) => format!(
            "no recent news for {label} with {} ({})",
            filters.join(" · "),
            keys.join(", ")
        ),
    }
}

/// The same invitation in Split and the full AlphAI views. Make the
/// entire action clickable, including when Open has no bound key.
pub(super) fn render_connect(f: &mut Frame, area: Rect, app: &mut App, title: &str) {
    let theme = &app.theme;
    let block = theme.panel_titled(format!(" {title} "));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    let mut spans = Vec::new();
    if let Some(key) = keycap::key_word(app, Action::Open) {
        keycap::push_cap(&mut spans, &mut Pills::new(), &key, None, theme);
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled("Connect AlphAI", keycap::lit_style(theme)));
    let action = Line::from(spans);
    let mut lines = Vec::new();
    let description = match app.view_id() {
        ViewId::Calendar => "Upcoming earnings and US economic releases",
        ViewId::Insider => "Insider purchases and sales from SEC Form 4",
        ViewId::Earnings => "Quarterly results and key metrics",
        ViewId::News => "Scored headlines and analysis for your watchlist",
        ViewId::Radar => "Which tickers get more news than they usually do",
        _ => "News, SEC filings and earnings",
    };
    if inner.height >= 3 && description.width() <= usize::from(inner.width) {
        lines.push(Line::from(description).bold());
    }
    if inner.height >= 6 {
        lines.push(Line::from(""));
    }
    let offset = lines.len() as u16;
    let width = action.width() as u16;
    lines.push(action);
    if inner.height >= 6 {
        lines.push(Line::from(""));
    }
    let signup = if inner.width >= 32 {
        "Get a free API key at alphai.io"
    } else {
        "Free key at alphai.io"
    };
    let signup = Marked::copy(signup, theme.subtle(), theme);
    let signup_row = lines.len() as u16;
    lines.push(signup.line.clone());
    if inner.height >= 6 {
        lines.push(Line::from("Account → API keys").style(theme.subtle()));
    }
    let body = super::centered(area, inner.width, lines.len() as u16);
    let x = centered_x(body, signup.line.width() as u16);
    signup.record(&mut app.hits, x, body.y + signup_row, body);
    let x = centered_x(body, width);
    app.hits.buttons.push((
        Rect::new(x, body.y + offset, width.min(body.width), 1),
        Button::Key(Action::Open),
    ));
    f.render_widget(Paragraph::new(lines).centered(), body);
}

/// The frame of the Split news panel and the key of the feed to draw in it.
/// None when there is nothing to list yet, and then what stands in for the
/// list is already drawn.
pub(crate) fn strip_frame(
    f: &mut Frame,
    area: Rect,
    app: &mut App,
) -> Option<(Block<'static>, String)> {
    if !app.alphai_enabled {
        render_connect(f, area, app, "News");
        return None;
    }
    let key = app.news_cache_key();
    let symbol = app.selected_symbol().to_string();
    let (block, buttons) = NewsTitle::of(app, &symbol, false).panel(area, &app.theme);
    // Its scope and score keys act on its feed with the arrows on it or not.
    app.hits.buttons.extend(buttons);
    if render_gate(f, area, &block, app, &key) {
        return None;
    }
    if app.feeds[&key].articles.is_empty() {
        let msg = empty_feed_message(app, app.news_scope, app.news_scope.label(&symbol));
        f.render_widget(
            Paragraph::new(Line::from(msg).style(app.theme.subtle()))
                .wrap(Wrap { trim: true })
                .block(block),
            area,
        );
        return None;
    }
    // Paging belongs to the cursor, and so does the row that offers it.
    if !app.split_news {
        return Some((block, key));
    }
    let bundle = &app.feeds[&key];
    let hint = feed_bottom_hint(
        bundle.gated,
        bundle.page_error.as_deref(),
        bundle.next_cursor.is_some(),
        app.is_loading(&key),
        app.news_selected + 1 >= bundle.articles.len(),
        &app.theme,
    );
    let Some(hint) = hint else {
        return Some((block, key));
    };
    let block = block.title_bottom(hint.line.clone());
    let bottom = area.bottom().saturating_sub(1);
    hint.record_title(&mut app.hits, area, bottom);
    Some((block, key))
}

/// Compact news strip for the Split view: the freshest articles for the
/// current scope, one line each. The card pane lives in the News view.
pub fn render_panel(f: &mut Frame, area: Rect, app: &mut App) {
    let Some((block, key)) = strip_frame(f, area, app) else {
        return;
    };
    let scope = app.news_scope;
    let bundle = &app.feeds[&key];
    let rows_area = block.inner(area);
    let last = bundle
        .articles
        .len()
        .saturating_sub(usize::from(rows_area.height));
    let mut first = app.strip.first(&key, &bundle.articles, last);
    let cursor = app.split_news.then_some(app.news_selected);
    if let Some(cursor) = cursor {
        let height = usize::from(rows_area.height);
        first = first.clamp((cursor + 1).saturating_sub(height), cursor);
    }

    let now = Utc::now();
    // The cursor is a tint of its row: a marker column would push the rows
    // aside whenever the arrows come and go.
    let symbol = app.selected_symbol();
    let widths = article_widths(
        scope,
        false,
        category_width(&bundle.articles, scope, symbol),
    );
    let ctx = RowCtx {
        scope,
        symbol,
        now,
        full: false,
        theme: &app.theme,
        title_w: title_width(&widths, area.width, false),
    };
    let rows: Vec<Row> = bundle
        .articles
        .iter()
        .enumerate()
        .skip(first)
        .map(|(i, a)| {
            let row = article_row(a, &ctx, app.is_unseen(&key, a));
            if cursor == Some(i) {
                row.style(app.theme.selected())
            } else {
                row
            }
        })
        .collect();
    f.render_widget(Table::new(rows, widths).block(block), area);
    app.hits.list(rows_area, first, ListKind::NewsStrip);
    app.strip = StripScroll::drawn(key, &bundle.articles, first, last);
}

/// What a feed row needs beyond the article itself: the same for every row
/// of one render pass.
#[derive(Clone, Copy)]
struct RowCtx<'a> {
    scope: NewsScope,
    symbol: &'a str,
    now: DateTime<Utc>,
    /// The full News view carries the novelty column; the Split strip does not.
    full: bool,
    theme: &'a Theme,
    /// Columns the title gets, for ellipsizing.
    title_w: usize,
}

/// One article as a table row: age, score, novelty (full News view only),
/// sentiment (or tickers plus outlet count outside the ticker scope),
/// category, title. Shared by the News view (`full`) and the Split strip.
fn article_row(a: &Article, ctx: &RowCtx, unseen: bool) -> Row<'static> {
    let RowCtx {
        scope,
        symbol,
        now,
        full,
        theme,
        title_w,
    } = *ctx;
    // Breaking rows stand out: a fresh age renders in the accent color.
    let age = if is_fresh(a, now) {
        Cell::from(a.age(now)).style(Style::new().fg(theme.accent))
    } else {
        Cell::from(a.age(now)).style(theme.subtle())
    };
    let mut cells = vec![age, score_cell(a.score(), theme)];
    if full {
        cells.push(novelty_cell(a.novelty(), theme));
    }
    if scope.is_ticker() {
        cells.push(sentiment_cell(a.sentiment_for(symbol), theme));
    } else {
        let tickers: Vec<&str> = a
            .enrichment
            .tickers
            .iter()
            .take(2)
            .map(String::as_str)
            .collect();
        cells.push(Cell::from(tickers.join(",")).bold());
    }
    cells.push(sources_cell(a.sources_badge(), theme));
    cells.push(category_cell(a, scope, symbol, theme));
    let room = if unseen {
        title_w.saturating_sub(2)
    } else {
        title_w
    };
    let title = crate::event::row_title(a, scope, symbol, room);
    cells.push(title_cell_with(
        title.text.into_owned(),
        title.detail,
        unseen,
        theme,
        title_w,
    ));
    Row::new(cells)
}

/// `title_cell` with an optional detail after the title: a corporate
/// event's summary, set off in the subtle tier, which `event::row_title`
/// only offers when title and detail both fit.
fn title_cell_with(
    title: String,
    detail: Option<String>,
    unseen: bool,
    theme: &Theme,
    width: usize,
) -> Cell<'static> {
    let Some(detail) = detail else {
        return title_cell(title, Style::new(), unseen, theme, width);
    };
    let mut spans = Vec::new();
    if unseen {
        spans.push(Span::styled("● ", Style::new().fg(theme.accent)));
    }
    spans.push(Span::raw(title));
    spans.push(Span::styled(format!("  {detail}"), theme.subtle()));
    Cell::from(Line::from(spans))
}

/// Title cell of a feed row; rows new since the reader last looked carry
/// the accent unseen marker until the cursor rests on them. Titles longer
/// than the column end in an ellipsis instead of being cut mid-word by the
/// table layout (`width` 0 leaves that to ratatui).
pub(crate) fn title_cell(
    title: String,
    style: Style,
    unseen: bool,
    theme: &Theme,
    width: usize,
) -> Cell<'static> {
    if unseen {
        // The marker eats two columns of the same cell.
        let title = crate::ui::ellipsize(&title, width.saturating_sub(2));
        Cell::from(Line::from(vec![
            Span::styled("● ", Style::new().fg(theme.accent)),
            Span::styled(title, style),
        ]))
    } else {
        Cell::from(Span::styled(crate::ui::ellipsize(&title, width), style))
    }
}

/// Columns the title column ends up with, derived from the same constraint
/// list the table is built from: everything else is a fixed Length, plus
/// one blank column between cells, the borders and (in the navigable
/// views) the selection marker.
pub(crate) fn title_width(widths: &[Constraint], area_width: u16, marker: bool) -> usize {
    let fixed: u16 = widths
        .iter()
        .filter_map(|c| match c {
            Constraint::Length(n) => Some(*n),
            _ => None,
        })
        .sum();
    let gaps = widths.len().saturating_sub(1) as u16;
    let chrome = 2 + if marker { 2 } else { 0 };
    area_width.saturating_sub(fixed + gaps + chrome) as usize
}

fn article_widths(scope: NewsScope, full: bool, category_w: u16) -> Vec<Constraint> {
    let mut widths = vec![Constraint::Length(4), Constraint::Length(2)];
    if full {
        widths.push(Constraint::Length(2)); // novelty
    }
    if scope.is_ticker() {
        widths.push(Constraint::Length(2)); // sentiment glyph
    } else {
        widths.push(Constraint::Length(12)); // tickers
    }
    widths.push(Constraint::Length(3)); // outlet count
    widths.push(Constraint::Length(category_w));
    widths.push(Constraint::Min(20)); // title
    widths
}

/// The line over the list: what the scope covers and the scope after it,
/// or the ticker's sentiment.
fn head_line(app: &App, sentiment: Option<&crate::alphai::SentimentSummary>) -> Marked {
    let subtle = app.theme.subtle();
    let scope = |covers: String, next: &str| {
        let mut line = Marked::default();
        line.push(format!(" {covers} · "), subtle);
        let at = line.line.width();
        line.push("f", keycap::cap_style(&app.theme));
        line.push(format!(": {next}"), subtle);
        line.mark_from(at, Press::Action(Action::CycleScope));
        line
    };
    match app.news_scope {
        NewsScope::Market => {
            let grouping = if app.collapse_news {
                "reprints collapsed (×N = outlets)"
            } else {
                "all articles"
            };
            return scope(format!("market-wide feed · {grouping}"), "trending");
        }
        NewsScope::Trending => {
            let next = format!("back to {}", app.selected_symbol());
            return scope("trending · top 10 of the last 48h".into(), &next);
        }
        NewsScope::Events => {
            let covers = "corporate events · SEC filings and press releases";
            return scope(covers.into(), "market");
        }
        NewsScope::Ticker => {}
    }
    let Some(s) = sentiment else {
        return Marked::default();
    };
    let faint = app.theme.faint();
    Marked::from(Line::from(vec![
        Span::styled(format!(" {}d sentiment  ", s.days), subtle),
        Span::styled(
            format!("▲ {} bullish", s.bullish),
            Style::new().fg(app.theme.pos),
        ),
        Span::styled(" · ", faint),
        Span::styled(format!("{} neutral", s.neutral), subtle),
        Span::styled(" · ", faint),
        Span::styled(
            format!("▼ {} bearish", s.bearish),
            Style::new().fg(app.theme.neg),
        ),
        Span::styled(format!("  ({} scored)", s.total), subtle),
    ]))
}

/// Renders the error / loading placeholder when there is nothing to
/// list yet. Returns true when the caller should stop.
pub fn render_gate(f: &mut Frame, area: Rect, block: &Block, app: &mut App, key: &str) -> bool {
    let missing = !app.feeds.contains_key(key);
    render_gate_with(f, area, block, app, key, missing)
}

/// The same states for a surface that is not a feed: `missing` says
/// whether its payload has landed yet.
pub fn render_gate_with(
    f: &mut Frame,
    area: Rect,
    block: &Block,
    app: &mut App,
    key: &str,
    missing: bool,
) -> bool {
    if let Some(err) = app.alphai_errors.get(key) {
        let theme = app.theme;
        let inner = block.inner(area);
        let red = Style::new().fg(theme.error);
        // Wrapped by hand, so the retry under it has a row to click on. A
        // key that was refused says where to get another.
        let mut lines = vec![Marked::default()];
        for row in wrap_text(err, inner.width.saturating_sub(4), red) {
            lines.push(Marked::copy(&format!("  {row}"), red, &theme));
        }
        lines.push(Marked::default());
        let mut retry = Marked::default();
        retry.push("  ", theme.subtle());
        let at = retry.line.width();
        retry.push("press ", theme.subtle());
        retry.push("r", keycap::key_style(&theme));
        retry.push(" to retry", theme.subtle());
        retry.mark_from(at, Press::Action(Action::Refresh));
        lines.push(retry);
        let text: Vec<Line> = lines.iter().map(|l| l.line.clone()).collect();
        f.render_widget(Paragraph::new(text).block(block.clone()), area);
        record_lines(&mut app.hits, &lines, inner, 0);
        return true;
    }
    if missing {
        f.render_widget(
            Paragraph::new(Line::from("loading…").style(app.theme.subtle())).block(block.clone()),
            area,
        );
        return true;
    }
    false
}

/// The AI impact analysis to show for an article: the context ticker's when
/// present, otherwise the first enriched ticker's (market/trending rows where
/// the selected symbol is not mentioned).
pub fn display_impact<'a>(a: &'a Article, ticker: &str) -> Option<&'a crate::alphai::Impact> {
    a.impact_for(ticker)
        .or_else(|| a.enrichment.tickers.first().and_then(|t| a.impact_for(t)))
}

/// A panel title that is a heading plus its keys, each on its plate with
/// its word: " card  v  expand ".
pub(crate) fn hint_title(heading: &str, hints: &[marked::Hint], theme: &Theme) -> Marked {
    let style = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
    let mut title = Marked::from(Line::from(Span::styled(heading.to_string(), style)));
    for (key, word, press) in hints {
        let at = title.line.width();
        title.push(
            format!(" {} ", keycap::label(key)),
            keycap::key_style(theme),
        );
        title.push(format!(" {word}"), theme.subtle());
        if let Some(press) = press {
            title.mark_from(at, *press);
        }
        title.push(" ", theme.subtle());
    }
    title
}

/// The outlet and the age at the top of an article card; either can be
/// empty.
pub(crate) fn source_meta(a: &Article) -> (String, String) {
    let source = if a.original.source_domain.is_empty() {
        a.original.source.clone()
    } else {
        a.original.source_domain.clone()
    };
    let mut age = a.age(Utc::now());
    if !age.is_empty() {
        age.push_str(" ago");
    }
    (source, age)
}

/// Under 15 minutes old counts as breaking; unparsable timestamps never do.
pub(crate) fn is_fresh(a: &Article, now: DateTime<Utc>) -> bool {
    a.published()
        .is_some_and(|ts| (now - ts).num_minutes() < 15)
}

pub fn score_cell(score: i64, theme: &Theme) -> Cell<'static> {
    let style = match score {
        8..=10 => Style::new().fg(theme.score_high).bold(),
        6..=7 => Style::new(),
        _ => theme.faint(),
    };
    Cell::from(format!("{score:>2}")).style(style)
}

pub(crate) fn sentiment_cell(sentiment: Option<&str>, theme: &Theme) -> Cell<'static> {
    let (glyph, style) = sentiment_mark(sentiment, theme);
    Cell::from(glyph).style(style)
}

pub(crate) fn sentiment_mark(sentiment: Option<&str>, theme: &Theme) -> (&'static str, Style) {
    match sentiment {
        Some("positive") => ("▲", Style::new().fg(theme.pos)),
        Some("negative") => ("▼", Style::new().fg(theme.neg)),
        Some(_) => ("·", theme.faint()),
        None => (" ", Style::new()),
    }
}

/// Novelty 1-10, always muted so it reads apart from the styled score.
fn novelty_cell(novelty: Option<i64>, theme: &Theme) -> Cell<'static> {
    match novelty {
        Some(n) => Cell::from(format!("{n:>2}")).style(theme.subtle()),
        None => Cell::from("  "),
    }
}

/// Outlet count on story-collapsed rows: "×7" when more than one outlet.
fn sources_cell(count: Option<i64>, theme: &Theme) -> Cell<'static> {
    match count {
        Some(n) => Cell::from(format!("×{n}")).style(theme.subtle()),
        None => Cell::from("   "),
    }
}

/// The category cell. Every row names its category, the catch-all "other"
/// included: left blank, a third of a ticker's feed read as if the column
/// was not there. Primary documents name themselves instead (see
/// `category_label`). A category this build does not know yet shows as the
/// server spells it.
fn category_cell(a: &Article, scope: NewsScope, symbol: &str, theme: &Theme) -> Cell<'static> {
    let (label, highlight) = category_label(a, scope, symbol);
    let style = if highlight {
        Style::new().fg(theme.accent)
    } else {
        theme.subtle()
    };
    Cell::from(label).style(style)
}

/// The category column's text, and whether it names a primary document (a
/// filing or a release with a typed event) rather than coverage: those are
/// drawn in the accent. An earnings filing names its form, with `guide↑` or
/// `guide↓` when the release also moved its outlook (a bare arrow would read
/// as a verdict on the quarter). Any other typed event names itself
/// (`offering`, `m&a`, `dividend ↑`).
pub(crate) fn category_label(a: &Article, scope: NewsScope, symbol: &str) -> (String, bool) {
    let event = crate::event::for_row(a, scope, symbol);
    if alphai::is_earnings_filing(a) {
        let form = if a.original.source.contains("6-K") {
            "6-K"
        } else {
            "8-K"
        };
        return match event.and_then(crate::event::guidance_arrow) {
            Some(arrow) => (format!("{form} guide{arrow}"), true),
            None => (form.into(), true),
        };
    }
    if let Some(e) = event.filter(|e| e.kind != "earnings") {
        return (crate::event::label(e), true);
    }
    let category = match a.enrichment.category.as_deref() {
        Some(api) => {
            category::by_api(api).map_or_else(|| api.replace('_', " "), |c| c.short.into())
        }
        None => String::new(),
    };
    (category, false)
}

/// The category column fits the longest label among the feed's rows, up to
/// the longest one there is: a feed of earnings and m&a keeps the title room
/// that "geopolitics" would take, which on a narrow list is the difference
/// between a readable ticker column and a cut one.
fn category_width(articles: &[Article], scope: NewsScope, symbol: &str) -> u16 {
    let longest = articles
        .iter()
        .map(|a| category_label(a, scope, symbol).0.width())
        .max()
        .unwrap_or(0);
    (longest as u16).clamp(3, category::COLUMN_WIDTH)
}
