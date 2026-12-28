//! The Split view's desk: the chart on the left, the selected ticker's
//! news in a column of its own, and the watchlist down the right side with
//! the story behind each ticker under its price.
//!
//! Both columns wrap their headlines instead of cutting them, so a line of
//! a list is no longer a line of the screen: the cards and the stories
//! record their own rows for the mouse. The cards say as much as the height
//! allows, from two lines a ticker to its name, its tone and the headlines
//! behind the lead one.

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::alphai::Article;
use crate::alphai::radar::Reading;
use crate::app::{App, NewsScope, StripScroll, TopStory};
use crate::domain::fmt_price;
use crate::event;
use crate::keymap::Action;
use crate::portfolio::{self, fmt_signed};
use crate::theme::Theme;
use crate::ui::article::{self, Card};
use crate::ui::chart::move_color;
use crate::ui::hits::{ListKind, Press, Scroll};
use crate::ui::{calendar, chart, ellipsize, keycap, news, overview, radar, split, summary};

/// Under this the three columns are too narrow to read, and the overview's
/// table says more.
const MIN_WIDTH: u16 = 120;
const MIN_HEIGHT: u16 = 20;
const TICKERS_W: (u16, u16) = (36, 60);
const NEWS_W: (u16, u16) = (34, 70);
/// The mark beside the selected card, and the gap after it.
const BAR_W: u16 = 2;
/// From this many rows the stories stand apart by a blank line.
const AIRY: u16 = 36;
/// Rows a short watchlist has to leave under it for the selected ticker's
/// top story to open there.
const STORY_MIN_H: u16 = 12;

pub(crate) fn fits(area: Rect) -> bool {
    area.width >= MIN_WIDTH && area.height >= MIN_HEIGHT
}

pub(crate) fn render_desk(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) {
    if !fits(area) {
        return overview::render_overview(f, area, app, now);
    }
    let [line, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let buttons = summary::render_day_line(f, line, app, now, &|_| overview::layout_switch(app));
    app.hits.buttons.extend(buttons);
    let share = |pct: u16, (min, max): (u16, u16)| (body.width * pct / 100).clamp(min, max);
    let [chart_area, news_area, list_area] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(share(24, NEWS_W)),
        Constraint::Length(share(25, TICKERS_W)),
    ])
    .areas(body);
    app.overview_bare = false;
    split::place_strip(app, true);
    let buttons = chart::render_chart(f, chart_area, app);
    app.hits.buttons.extend(buttons);
    render_news(f, news_area, app, now);
    if app.desk_card {
        return render_story(f, list_area, app);
    }
    let left = render_cards(f, list_area, app, now);
    if left.height > 0 {
        render_top_story(f, left, app);
    }
}

/// The story under the cursor in the tickers' column: over the screen the
/// card would hide the bar it is there to explain.
fn render_story(f: &mut Frame, area: Rect, app: &mut App) {
    let theme = app.theme;
    let symbol = app.selected_symbol().to_string();
    let article = app
        .visible_articles()
        .and_then(|list| list.get(app.news_selected));
    let card = article.map(|article| Card {
        article,
        symbol: &symbol,
        earnings: app.find_earnings_by_uid(&article.original.uid),
        extra: None,
        pages: app.article_pages(article),
    });
    let hint = [
        ("pgup/pgdn", "scroll", None),
        ("v", "close", Some(Press::Action(Action::Card))),
    ];
    let mut scroll = app.card_scroll;
    let drawn = article::render_pane(f, area, card, &hint, &mut scroll, &theme);
    drawn.record(&mut app.hits);
    app.card_scroll = scroll;
    app.hits.scrolls.push((area, Scroll::Card));
}

/// The story to open under the watchlist, by its row in the feed: the one
/// that leads the selected ticker's card, else the best scored.
fn top_story(app: &App) -> Option<usize> {
    if !app.alphai_enabled || !app.news_scope.is_ticker() {
        return None;
    }
    let articles = &app.feeds.get(&app.news_cache_key())?.articles;
    let reading = app
        .radar
        .get(&App::watchlist_radar_key())
        .and_then(|slot| slot.data.reading(app.selected_symbol()));
    reading
        .into_iter()
        .flat_map(|r| &r.evidence)
        .find_map(|e| {
            articles.iter().position(|a| {
                a.original.title == e.title || (!e.uid.is_empty() && a.original.uid == e.uid)
            })
        })
        .or_else(|| {
            // The feed is newest first, and of two equals the newer one leads.
            (0..articles.len()).min_by_key(|&i| std::cmp::Reverse(articles[i].score()))
        })
}

/// What the top story says about the selected ticker, read from the feed
/// that is already loaded.
fn render_top_story(f: &mut Frame, area: Rect, app: &mut App) {
    let Some(row) = top_story(app) else {
        return;
    };
    let theme = app.theme;
    let symbol = app.selected_symbol().to_string();
    let article = &app.feeds[&app.news_cache_key()].articles[row];
    let card = Card {
        article,
        symbol: &symbol,
        earnings: app.find_earnings_by_uid(&article.original.uid),
        extra: None,
        pages: app.article_pages(article),
    };
    let heading = format!(" {symbol} · top story ");
    let uid = article.original.uid.clone();
    let mut scroll = if app.top_story.uid == uid {
        app.top_story.scroll
    } else {
        0
    };
    let drawn = article::titled_card(f, area, &heading, &[], Some(card), &mut scroll, &theme);
    drawn.record(&mut app.hits);
    app.top_story = TopStory { uid, scroll };
    app.hits.scrolls.push((area, Scroll::TopStory));
    // The title and the source open their pages; the rest of the card is
    // the story's row in the news.
    for rect in theme.panel().inner(area).rows() {
        app.hits.list(rect, row, ListKind::NewsStrip);
    }
}

// -- the tickers ---------------------------------------------------------------

/// How much a card says. The first one the whole list fits in is used, so
/// four tickers get a paragraph each and thirty get two lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Density {
    /// The company's name, with the position and the extended session.
    name: bool,
    /// The story count against the usual one, the tone and the age.
    activity: bool,
    /// Lines the lead story may take.
    story: usize,
    /// Headlines behind the lead one.
    more: usize,
    gap: bool,
}

const DENSITIES: [Density; 6] = [
    Density {
        name: true,
        activity: true,
        story: 3,
        more: 2,
        gap: true,
    },
    Density {
        name: true,
        activity: true,
        story: 3,
        more: 0,
        gap: true,
    },
    Density {
        name: true,
        activity: true,
        story: 2,
        more: 0,
        gap: true,
    },
    Density {
        name: false,
        activity: true,
        story: 2,
        more: 0,
        gap: true,
    },
    Density {
        name: false,
        activity: true,
        story: 1,
        more: 0,
        gap: false,
    },
    Density {
        name: false,
        activity: false,
        story: 1,
        more: 0,
        gap: false,
    },
];

/// Draws the watchlist and gives back the rows it left for the top story.
fn render_cards(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) -> Rect {
    let width = usize::from(area.width.saturating_sub(2 + BAR_W + 1));
    let height = usize::from(area.height.saturating_sub(2));
    let covered = crate::alphai::radar::askable(&app.symbols);
    let build = |density: Density| -> Vec<Vec<Line<'static>>> {
        app.symbols
            .iter()
            .map(|s| card(app, s, covered.contains(s), density, width, now))
            .collect()
    };
    let mut cards = Vec::new();
    let mut gap = 0;
    for density in DENSITIES {
        cards = build(density);
        gap = usize::from(density.gap);
        let rows: usize = cards.iter().map(|c| c.len() + gap).sum();
        if rows.saturating_sub(gap) <= height {
            break;
        }
    }
    let rows: Vec<usize> = cards.iter().map(|c| c.len() + gap).collect();
    let taken = (rows.iter().sum::<usize>() - gap.min(rows.len()) + 2) as u16;
    let (area, left) = if taken + STORY_MIN_H <= area.height && top_story(app).is_some() {
        let [area, left] =
            Layout::vertical([Constraint::Length(taken), Constraint::Min(0)]).areas(area);
        (area, left)
    } else {
        (area, Rect::default())
    };
    let height = usize::from(area.height.saturating_sub(2));
    let cursor = app.watchlist_cursor();
    let first = first_card(&rows, app.desk_first, cursor, height + gap);
    app.desk_first = first;
    app.table_state.select(cursor);
    let shown = shown_from(&rows, first, height + gap);

    let heading = if shown < cards.len() {
        format!(
            " Watchlist · {}-{} of {} ",
            first + 1,
            first + shown,
            cards.len()
        )
    } else {
        format!(" Watchlist · {} ", cards.len())
    };
    // `d` is on the panel where it fits and in the help where it does not.
    let all = [
        (Action::AddTicker, "add", true),
        (Action::RemoveTicker, "remove", false),
        (Action::FindTicker, "find", true),
    ];
    let short = [all[0], all[2]];
    let actions: &[_] = if area.width >= 48 { &all } else { &short };
    let (block, buttons) =
        keycap::heading_with_actions(app, area, &heading, actions, !app.split_news);
    app.hits.buttons.extend(buttons);
    let status = radar::status(app, &App::watchlist_radar_key(), area.width, now);
    let block = block.title_bottom(status.right_aligned());
    let inner = block.inner(area);
    f.render_widget(block, area);

    let theme = app.theme;
    // The wheel works between the cards and under them too; only a card
    // takes a click.
    app.hits.list(inner, app.symbols.len(), ListKind::Watchlist);
    let mut y = inner.y;
    for (i, lines) in cards.into_iter().enumerate().skip(first).take(shown.max(1)) {
        let h = (lines.len() as u16).min(inner.bottom().saturating_sub(y));
        let rect = Rect {
            y,
            height: h,
            ..inner
        };
        if cursor == Some(i) {
            // A color can sit under the whole card. Inverted, the figures
            // would turn into colored patches, so there only the ticker is.
            let marked = if theme.selection == Color::Reset {
                Rect {
                    x: rect.x + BAR_W,
                    width: (app.symbols[i].width() as u16).min(rect.width.saturating_sub(BAR_W)),
                    y: rect.y,
                    height: h.min(1),
                }
            } else {
                rect
            };
            f.buffer_mut().set_style(marked, theme.selected());
        }
        for (row, line) in lines.into_iter().take(usize::from(h)).enumerate() {
            let at = Rect {
                y: y + row as u16,
                height: 1,
                ..inner
            };
            if cursor == Some(i) {
                let bar = cursor_bar(!app.split_news, &theme);
                f.render_widget(bar, Rect { width: 1, ..at });
            }
            let text = Rect {
                x: at.x + BAR_W,
                width: at.width.saturating_sub(BAR_W),
                ..at
            };
            f.render_widget(Paragraph::new(line), text);
        }
        if h > 0 {
            app.hits.cards.push((rect, i));
        }
        y = y.saturating_add(h + gap as u16);
        if y >= inner.bottom() {
            break;
        }
    }
    left
}

/// The mark beside the cursor's card or story, lit where the arrows are.
fn cursor_bar(active: bool, theme: &Theme) -> Span<'static> {
    let style = if active {
        Style::new().fg(theme.accent)
    } else {
        theme.faint()
    };
    Span::styled("▌", style)
}

/// How many cards fit from `first` on.
fn shown_from(rows: &[usize], first: usize, height: usize) -> usize {
    let mut used = 0;
    rows[first.min(rows.len())..]
        .iter()
        .take_while(|h| {
            used += **h;
            used <= height
        })
        .count()
}

/// The first card to draw: the one that was first, moved no further than it
/// takes to show the cursor's card whole, and back up where the end of the
/// list would leave rows empty.
fn first_card(rows: &[usize], was: usize, cursor: Option<usize>, height: usize) -> usize {
    let mut first = was.min(rows.len().saturating_sub(1));
    if let Some(cursor) = cursor {
        first = first.min(cursor);
        while first < cursor && first + shown_from(rows, first, height) <= cursor {
            first += 1;
        }
    }
    while first > 0 && rows[first - 1..].iter().sum::<usize>() <= height {
        first -= 1;
    }
    first
}

/// `covered` is whether the radar's request names the ticker.
fn card(
    app: &App,
    symbol: &str,
    covered: bool,
    density: Density,
    width: usize,
    now: DateTime<Utc>,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let quote = app.data.get(symbol).map(|d| &d.quote);
    let reading = app
        .radar
        .get(&App::watchlist_radar_key())
        .and_then(|slot| slot.data.reading(symbol));

    let mut figures = Vec::new();
    match quote {
        Some(q) => {
            figures.push(Span::styled(
                fmt_price(q.price),
                app.price_style(symbol, Style::new().fg(theme.text)),
            ));
            let pct = q
                .change_pct()
                .map_or("—".to_string(), |pct| format!("{pct:+.2}%"));
            figures.push(Span::styled(
                format!("{pct:>9}"),
                Style::new().fg(move_color(q.change(), theme)),
            ));
        }
        None if app.errors.contains_key(symbol) => {
            figures.push(Span::styled("error", Style::new().fg(theme.error)));
        }
        None => figures.push(Span::styled("…", theme.subtle())),
    }
    let mut lines = vec![spread(
        super::alerts::symbol(app, symbol).spans,
        figures,
        width,
    )];

    let extended = quote.and_then(|q| Some((q.extended_change_pct()?, q.extended_change())));
    let ext = extended.map(|(pct, change)| {
        vec![
            Span::styled("ext", theme.subtle()),
            Span::styled(
                format!("{:>9}", format!("{pct:+.2}%")),
                Style::new().fg(move_color(change, theme)),
            ),
        ]
    });
    let pnl = app.position(symbol).zip(quote).map(|(p, q)| {
        let pnl = p.pnl(portfolio::price(q));
        Span::styled(
            format!("P&L {}", fmt_signed(pnl)),
            Style::new().fg(move_color(Some(pnl), theme)),
        )
    });
    if density.name {
        let name = reading
            .and_then(|r| r.name.clone())
            .or_else(|| quote.and_then(|q| q.name.clone()))
            .unwrap_or_default();
        let mut left = Vec::new();
        if let Some(pnl) = pnl {
            left.push(pnl);
            left.push(Span::styled(" · ", theme.faint()));
        }
        left.push(Span::styled(name, theme.subtle()));
        let line = spread(left, ext.unwrap_or_default(), width);
        if !line.to_string().trim().is_empty() {
            lines.push(line);
        }
    } else if let Some(pnl) = pnl.filter(|_| density.activity) {
        lines.push(spread(vec![pnl], ext.unwrap_or_default(), width));
    }
    if !app.alphai_enabled {
        return lines;
    }
    if density.activity
        && let Some(r) = reading
    {
        lines.push(activity(r, width, theme, now));
    }

    let mut words = Vec::new();
    if let Some(flag) = calendar::report_flag(app, symbol, now) {
        let color = if flag.urgent {
            theme.warn
        } else {
            theme.accent
        };
        words.push((format!("{} ·", flag.compact), Style::new().fg(color)));
    }
    match reading {
        Some(r) => {
            for note in radar::context_notes(r, now) {
                words.push((format!("{note} ·"), Style::new().fg(theme.accent)));
            }
            if let Some(lead) = r.lead() {
                let style = if r.model_stories == 0 {
                    theme.subtle()
                } else {
                    Style::new().fg(theme.text)
                };
                words.push((lead.title.clone(), style));
            }
        }
        None => words.push((
            overview::no_reading(app, symbol, covered).to_string(),
            theme.faint(),
        )),
    }
    lines.extend(wrap(&words, width, density.story));
    if let Some(r) = reading {
        for story in r.evidence.iter().skip(1).take(density.more) {
            let title = ellipsize(&story.title, width.saturating_sub(2));
            lines.push(Line::from(vec![
                Span::styled("· ", theme.faint()),
                Span::styled(title, theme.subtle()),
            ]));
        }
    }
    lines
}

/// "news 22 / 16 ━╸──── ▼ 0.60" and the lead story's age. The gauge goes
/// first where they do not all fit.
fn activity(r: &Reading, width: usize, theme: &Theme, now: DateTime<Utc>) -> Line<'static> {
    let age = Span::styled(radar::lead_age(r, now), theme.subtle());
    let build = |gauge: bool| {
        let mut left = vec![Span::styled("news ", theme.subtle())];
        left.extend(radar::count_line(r, theme).spans);
        if gauge {
            left.push(Span::raw(" "));
            left.extend(radar::pace_line(r.news_z, theme).spans);
        }
        left.push(Span::raw(" "));
        left.extend(radar::tone_line(r.sent.value, theme).spans);
        left
    };
    let full = build(true);
    let used: usize = full.iter().map(Span::width).sum();
    let left = if used + 1 + age.width() <= width {
        full
    } else {
        build(false)
    };
    spread(left, vec![age], width)
}

/// `left` and `right` at the two ends of `width`. The right side is figures
/// and stays whole; the left one gives way.
fn spread(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let right_w: usize = right.iter().map(Span::width).sum();
    let mut room = width.saturating_sub(right_w + usize::from(right_w > 0));
    let mut spans = Vec::new();
    for span in left {
        if room == 0 {
            break;
        }
        let text = ellipsize(&span.content, room);
        room -= text.width().min(room);
        spans.push(Span::styled(text, span.style));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right_w))));
    spans.extend(right);
    Line::from(spans)
}

/// Word wrap over differently styled parts, at most `max` lines; what does
/// not fit ends in an ellipsis at the edge.
fn wrap(parts: &[(String, Style)], width: usize, max: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for (text, style) in parts {
        for word in text.split_whitespace() {
            let w = word.width();
            let last = lines.len() == max;
            let line = lines.last_mut().expect("starts with a line");
            if used > 0 && used + 1 + w > width {
                if last {
                    // A letter or two of a word says nothing.
                    let room = width - used;
                    if room >= 4 {
                        let part = ellipsize(word, room - 1);
                        line.push(Span::styled(format!(" {part}"), *style));
                    } else if room >= 1 {
                        line.push(Span::styled("…", *style));
                    } else if let Some(end) = line.last_mut() {
                        let shorter = ellipsize(&format!("{}…", end.content), end.width());
                        *end = Span::styled(shorter, end.style);
                    }
                    return lines.into_iter().map(Line::from).collect();
                }
                lines.push(Vec::new());
                used = 0;
            }
            let word = ellipsize(word, width);
            let w = word.width();
            let line = lines.last_mut().expect("starts with a line");
            if used > 0 {
                line.push(Span::raw(" "));
                used += 1;
            }
            line.push(Span::styled(word, *style));
            used += w;
        }
    }
    lines.into_iter().map(Line::from).collect()
}

// -- the stories ---------------------------------------------------------------

/// The feed of the current scope as a column: what a row of the News view
/// says beside the headline goes over it, and the headline wraps.
fn render_news(f: &mut Frame, area: Rect, app: &mut App, now: DateTime<Utc>) {
    let Some((block, key)) = news::strip_frame(f, area, app) else {
        return;
    };
    let inner = block.inner(area);
    f.render_widget(block, area);
    let theme = app.theme;
    let scope = app.news_scope;
    let symbol = app.selected_symbol().to_string();
    let text = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    let gap = u16::from(inner.height >= AIRY);
    let mut y = inner.y;
    let mut rows = Vec::new();
    let articles = &app.feeds[&key].articles;
    let tell = |a: &Article, rows: usize| {
        let unseen = app.is_unseen(&key, a);
        story(a, scope, &symbol, unseen, (text.width, rows), &theme, now)
    };
    let last = last_page(articles.len(), usize::from(inner.height + gap), |i| {
        tell(&articles[i], usize::MAX).len() + usize::from(gap)
    });
    let mut first = app.strip.first(&key, articles, last);
    let cursor = app.split_news.then_some(app.news_selected);
    if cursor.is_some() {
        let rows: Vec<usize> = articles
            .iter()
            .map(|a| tell(a, usize::MAX).len() + usize::from(gap))
            .collect();
        first = first_card(&rows, first, cursor, usize::from(inner.height + gap));
    }
    for (i, a) in articles.iter().enumerate().skip(first) {
        // A headline whose first line has no room would leave its meta line
        // dangling at the bottom.
        if y + 1 >= inner.bottom() {
            break;
        }
        let lines = tell(a, usize::from(inner.bottom() - y - 1));
        if cursor == Some(i) {
            // The same mark a ticker's card wears, and where the terminal's
            // own colors leave no tint for it, the age inverted alone.
            let marked = if theme.selection == Color::Reset {
                Rect {
                    y,
                    height: 1,
                    width: (a.age(now).width() as u16).min(text.width),
                    ..text
                }
            } else {
                Rect {
                    y,
                    height: lines.len() as u16,
                    ..inner
                }
            };
            f.buffer_mut().set_style(marked, theme.selected());
            for row in 0..lines.len() as u16 {
                let at = Rect::new(inner.x, y + row, 1, 1);
                f.render_widget(cursor_bar(true, &theme), at);
            }
        }
        for line in lines {
            f.render_widget(
                Paragraph::new(line),
                Rect {
                    y,
                    height: 1,
                    ..text
                },
            );
            rows.push((
                Rect {
                    y,
                    height: 1,
                    ..inner
                },
                i,
            ));
            y += 1;
        }
        if gap > 0 && y < inner.bottom() {
            rows.push((
                Rect {
                    y,
                    height: 1,
                    ..inner
                },
                i,
            ));
        }
        y += gap;
    }
    // The wheel turns the column wherever the pointer is in it, a row left
    // blank at the bottom included; that row names no story to click.
    let nobody = articles.len();
    app.strip = StripScroll::drawn(key, articles, first, last);
    app.hits.list(inner, nobody, ListKind::NewsStrip);
    // One region a line, each naming its story: the strip's rows are one
    // cell tall as far as the mouse is concerned.
    for (rect, i) in rows {
        app.hits.list(rect, i, ListKind::NewsStrip);
    }
}

/// The first story of the page that ends with the last one, for stories
/// `tall` rows high each.
fn last_page(len: usize, height: usize, tall: impl Fn(usize) -> usize) -> usize {
    let mut first = len.saturating_sub(1);
    let mut used = if len == 0 { 0 } else { tall(first) };
    while first > 0 {
        used += tall(first - 1);
        if used > height {
            break;
        }
        first -= 1;
    }
    first
}

fn story(
    a: &Article,
    scope: NewsScope,
    symbol: &str,
    unseen: bool,
    (width, rows): (u16, usize),
    theme: &Theme,
    now: DateTime<Utc>,
) -> Vec<Line<'static>> {
    let age = if news::is_fresh(a, now) {
        Style::new().fg(theme.accent)
    } else {
        theme.subtle()
    };
    let score = match a.score() {
        8.. => Style::new().fg(theme.score_high).bold(),
        6..=7 => Style::new().fg(theme.text),
        _ => theme.subtle(),
    };
    let mut meta = vec![Span::styled(a.age(now), age)];
    if scope.is_ticker() {
        let (glyph, style) = news::sentiment_mark(a.sentiment_for(symbol), theme);
        meta.push(Span::styled(format!("  {glyph}"), style));
    } else {
        let tickers: Vec<&str> = a
            .enrichment
            .tickers
            .iter()
            .take(3)
            .map(String::as_str)
            .collect();
        meta.push(Span::styled(
            format!("  {}", tickers.join(" ")),
            Style::new().add_modifier(Modifier::BOLD),
        ));
    }
    meta.push(Span::styled(format!(" {}", a.score()), score));
    let (category, primary) = news::category_label(a, scope, symbol);
    let style = if primary {
        Style::new().fg(theme.accent)
    } else {
        theme.subtle()
    };
    meta.push(Span::styled(format!("  {category}"), style));
    if let Some(n) = a.sources_badge() {
        meta.push(Span::styled(format!("  ×{n}"), theme.subtle()));
    }
    let mut words = Vec::new();
    if unseen {
        words.push(("●".to_string(), Style::new().fg(theme.accent)));
    }
    let title = event::row_title(a, scope, symbol, usize::MAX);
    words.push((title.text.into_owned(), Style::new().fg(theme.text)));
    if let Some(detail) = title.detail {
        words.push((detail, theme.subtle()));
    }
    let max = if width < 46 { 3 } else { 2 };
    let width = usize::from(width);
    let mut lines = vec![spread(meta, Vec::new(), width)];
    lines.extend(wrap(&words, width, max.min(rows)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn wrapping_keeps_words_and_marks_what_it_drops() {
        let parts = |s: &str| vec![(s.to_string(), Style::new())];
        assert_eq!(
            text(&wrap(&parts("one two three four"), 9, 3)),
            ["one two", "three", "four"]
        );
        for max in 1..4 {
            for width in 4..14 {
                let lines = text(&wrap(&parts("aaaa bbbbbbbbbbbb cc dddd ee"), width, max));
                assert!(lines.len() <= max);
                assert!(
                    lines.iter().all(|l| l.width() <= width),
                    "{width}: {lines:?}"
                );
            }
        }
        assert_eq!(text(&wrap(&parts("abcd efgh"), 4, 1)), ["abc…"]);
        // The last line runs to the edge rather than to the last whole word.
        assert_eq!(text(&wrap(&parts("abcd efghij"), 9, 1)), ["abcd efg…"]);
        assert_eq!(text(&wrap(&[], 10, 2)), [""]);
    }

    #[test]
    fn the_cursor_card_is_always_whole_and_no_rows_are_wasted() {
        let rows = [4, 2, 5, 3, 3, 4, 2, 6, 3, 3];
        for height in 6..34 {
            let mut first = 0;
            for cursor in (0..rows.len()).chain((0..rows.len()).rev()) {
                first = first_card(&rows, first, Some(cursor), height);
                let shown = shown_from(&rows, first, height);
                assert!(
                    (first..first + shown).contains(&cursor),
                    "{height}: {cursor} is off {first}+{shown}"
                );
                assert!(
                    first == 0 || rows[first - 1..].iter().sum::<usize>() > height,
                    "{height}: empty rows under the last card"
                );
            }
        }
        assert_eq!(first_card(&[], 3, None, 10), 0);
    }
}
