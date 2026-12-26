//! Full-article card: a modal overlay (v in the News/Insider views) showing
//! everything the AlphAI enrichment carries for the selected article. Pure
//! render — the data was already fetched with the list, so opening the card
//! costs no API requests.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::alphai::{self, Article, EarningsRead, KeyMetric, TickerAnalysis};
use crate::app::App;
use crate::event;
use crate::keymap::Action;
use crate::theme::Theme;
use crate::ui::hits::{Hits, Modal, Press};
use crate::ui::marked::{self, Mark, Marked};
use crate::ui::{ViewId, centered, news, view_index, wrap_text};

/// The pages behind an article: the one Enter opens, and the two it picks
/// from, each under its own name on the card.
#[derive(Clone, Debug, Default)]
pub struct Pages {
    pub enter: Option<String>,
    pub alphai: Option<String>,
    pub original: Option<String>,
}

/// What a card shows.
pub struct Card<'a> {
    pub article: &'a Article,
    pub symbol: &'a str,
    pub earnings: Option<&'a EarningsRead>,
    /// The extras the chart bundle knows about a Form 4 filing (stake
    /// moved, tranches, late filing), alongside the structured trade facts.
    pub extra: Option<String>,
    pub pages: Pages,
}

/// Where a card's links and keys landed. The panes draw from borrowed app
/// state, so the caller records them once that borrow is over.
#[must_use]
#[derive(Default)]
pub struct Drawn {
    area: Rect,
    inner: Rect,
    title: Marked,
    head: Vec<Marked>,
    scroll: u16,
    /// The pointer to the full earnings read, where the text wrapped to.
    earnings: Option<Rect>,
}

impl Drawn {
    pub fn record(self, hits: &mut Hits) {
        self.title.record_title(hits, self.area, self.area.y);
        marked::record_lines(hits, &self.head, self.inner, self.scroll);
        // Under an overlay the digits do nothing, so neither does a click.
        if let Some(area) = self.earnings.filter(|_| hits.drawn_on().is_none()) {
            let six = Press::View(view_index(ViewId::Earnings));
            hits.text(None, area, Mark::Key(six));
        }
    }
}

/// The fullscreen card overlay (v in the News/Insider views).
pub fn render(f: &mut Frame, app: &mut App) {
    let Some(a) = app
        .visible_articles()
        .and_then(|list| list.get(app.news_selected))
    else {
        // The list changed under the overlay (ticker switch race): self-heal.
        app.article_overlay = Default::default();
        return;
    };

    let area = centered(
        f.area(),
        94.min(f.area().width.saturating_sub(4)),
        26.min(f.area().height.saturating_sub(4)),
    );
    f.render_widget(Clear, area);
    let out = marked::reading_keys(&app.theme);
    let block = app
        .theme
        .modal()
        .title(app.theme.heading(" Article "))
        .title_top(out.line.clone().right_aligned())
        .border_style(Style::new().fg(app.theme.accent));
    let earnings = app.find_earnings_by_uid(&a.original.uid);
    let extra = app
        .feeds
        .get(&alphai::insider_key(app.selected_symbol()))
        .and_then(|b| super::insider::event_extra(b.insider_trades(), &a.original.uid));
    let card = Card {
        article: a,
        symbol: app.selected_symbol(),
        earnings,
        extra,
        pages: app.article_pages(a),
    };
    let mut scroll = app.article_overlay.scroll;
    let drawn = render_card(f, area, block, &card, &mut scroll, &app.theme);
    app.article_overlay.scroll = scroll;
    app.hits.overlay(area, Modal::Article);
    out.record_right(&mut app.hits, area, area.y);
    drawn.record(&mut app.hits);
}

/// The card as an embedded pane with the caller's own key hints. Scrolls
/// via `scroll`; an empty selection renders a bare frame.
pub fn render_pane(
    f: &mut Frame,
    area: Rect,
    card: Option<Card>,
    hint: &[marked::Hint],
    scroll: &mut u16,
    theme: &Theme,
) -> Drawn {
    titled_card(f, area, " card ", hint, card, scroll, theme)
}

/// The card read in place in the News chart layout (v there): the full
/// width under the chart, scrolled by the overlay's own keys.
pub fn render_reading(
    f: &mut Frame,
    area: Rect,
    card: Option<Card>,
    scroll: &mut u16,
    theme: &Theme,
) -> Drawn {
    let hint = [
        ("↑↓", "scroll", None),
        ("⏎", "open", Some(Press::Action(Action::Open))),
        ("v", "back", Some(Press::Action(Action::Card))),
    ];
    titled_card(f, area, " article ", &hint, card, scroll, theme)
}

/// The card as a panel under the caller's own `heading`.
pub(crate) fn titled_card(
    f: &mut Frame,
    area: Rect,
    heading: &str,
    hint: &[marked::Hint],
    card: Option<Card>,
    scroll: &mut u16,
    theme: &Theme,
) -> Drawn {
    let title = news::hint_title(heading, hint, theme);
    let block = theme.panel().title(title.line.clone());
    let Some(card) = card else {
        f.render_widget(block, area);
        return Drawn::default();
    };
    Drawn {
        title,
        ..render_card(f, area, block, &card, scroll, theme)
    }
}

/// Shared card body: clamps the scroll to the wrapped height and renders.
/// The height estimate divides by character width instead of real word-wrap
/// points, so it can be off by a line or two on very long cards; harmless
/// for a clamp, but no row to put a link on: the links all sit in the head,
/// which is wrapped here by hand.
fn render_card(
    f: &mut Frame,
    area: Rect,
    block: Block,
    card: &Card,
    scroll: &mut u16,
    theme: &Theme,
) -> Drawn {
    let inner = block.inner(area);
    let head = card_head(card, inner.width, theme);
    let mut lines: Vec<Line> = head.iter().map(|l| l.line.clone()).collect();
    lines.extend(card_lines(card, inner.width, theme));
    let max_scroll = wrapped_height(&lines, inner.width).saturating_sub(inner.height);
    *scroll = (*scroll).min(max_scroll);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((*scroll, 0))
            .block(block),
        area,
    );
    let earnings = [FULL_READ, READ_ELSEWHERE]
        .iter()
        .find_map(|text| find_text(f.buffer_mut(), inner, text));
    Drawn {
        area,
        inner,
        title: Marked::default(),
        head,
        scroll: *scroll,
        earnings,
    }
}

/// How the card points at the Earnings view: under its own summary of the
/// read, and where no read is cached.
const FULL_READ: &str = "press 6 for the full read";
const READ_ELSEWHERE: &str = "Earnings read · press 6";

/// Where `text` was drawn in `area`, when it is on one row. It sits below
/// wrapped paragraphs whose height only the frame knows.
fn find_text(buf: &Buffer, area: Rect, text: &str) -> Option<Rect> {
    let width = text.width() as u16;
    let area = area.intersection(buf.area);
    area.rows().find_map(|row| {
        (row.x..=row.right().checked_sub(width)?)
            .find(|&x| {
                let mut cells = (x..x + width).map(|x| buf[(x, row.y)].symbol());
                text.graphemes(true).all(|g| cells.next() == Some(g))
            })
            .map(|x| Rect::new(x, row.y, width, 1))
    })
}

/// The title, which opens what Enter opens, and under it the two pages by
/// name with the article's age.
fn card_head(card: &Card, width: u16, theme: &Theme) -> Vec<Marked> {
    let a = card.article;
    let title = a
        .insider
        .as_ref()
        .filter(|t| !t.insider_name.is_empty() && !a.enrichment.tickers.is_empty())
        .map(|t| {
            if t.role().is_empty() {
                format!("{} · {}", a.enrichment.tickers.join(", "), t.insider_name)
            } else {
                format!(
                    "{} · {} ({})",
                    a.enrichment.tickers.join(", "),
                    t.insider_name,
                    t.role()
                )
            }
        })
        .unwrap_or_else(|| a.original.title.clone());
    let mut lines: Vec<Marked> = wrap_text(&title, width, Style::new())
        .into_iter()
        .map(|row| {
            let mut line = Marked::default();
            let text = row.to_string();
            match &card.pages.enter {
                Some(url) => {
                    let style = marked::link_style(theme).bold();
                    line.push_marked(text, style, Mark::Page(url.clone()));
                }
                None => line.push(text, Style::new().bold()),
            }
            line
        })
        .collect();
    let page = |url: &Option<String>| url.clone().map(Mark::Page);
    let mut parts = Vec::new();
    if card.pages.alphai.is_some() {
        parts.push((marked::SITE.to_string(), page(&card.pages.alphai)));
    }
    let (source, age) = news::source_meta(a);
    if !source.is_empty() {
        parts.push((source, page(&card.pages.original)));
    }
    if !age.is_empty() {
        parts.push((age, None));
    }
    lines.extend(marked::flow(parts, width, theme));
    lines
}

/// Lead with the selected ticker's analysis, or the filing's structured
/// facts. The general summary and other companies follow that context.
fn card_lines(card: &Card, width: u16, theme: &Theme) -> Vec<Line<'static>> {
    let Card {
        article: a,
        symbol,
        earnings,
        ref extra,
        ..
    } = *card;
    let mut lines = Vec::new();
    let extra = extra.as_deref();
    lines.extend(trade_lines(a, extra, width as usize, theme));
    lines.extend(event_lines(a, width as usize, theme));
    let selected = a.enrichment.ai_trading_insights.as_ref().and_then(|i| {
        i.ticker_analysis
            .iter()
            .find(|t| t.ticker.eq_ignore_ascii_case(symbol) && t.impact_analysis.is_some())
    });
    if let Some(t) = selected {
        lines.push(Line::from(""));
        lines.extend(impact_lines(t, theme));
    }
    if !a.original.summary.is_empty() {
        lines.push(Line::from(""));
        lines.push(section(
            if a.insider.is_some() {
                "Filing summary"
            } else {
                "Summary"
            },
            theme,
        ));
        lines.push(Line::from(a.original.summary.clone()));
    }

    // Earnings filings: the read, when one is already cached. The card
    // never fetches, so scrolling the feed costs nothing; the full read is
    // one keypress away in the Earnings view.
    if let Some(read) = earnings {
        lines.push(Line::from(""));
        let r = read.report();
        lines.push(Line::from(vec![
            Span::styled(
                format!(
                    "Earnings read · {}",
                    alphai::short_fiscal_period(&r.fiscal_period)
                ),
                Style::new().fg(theme.accent),
            ),
            verdict_span(&r.verdict, theme),
        ]));
        if !r.verdict_reason.is_empty() {
            lines.push(Line::from(format!("  {}", r.verdict_reason)));
        }
        for m in card_metrics(&r.key_metrics) {
            let mut row = format!("  {} {}", m.name, alphai::short_metric(&m.value));
            for (change, label) in [(&m.qoq_change, "q/q"), (&m.yoy_change, "y/y")] {
                if let Some(c) = change.as_deref().filter(|c| !c.trim().is_empty()) {
                    row.push_str(&format!(" · {} {label}", alphai::signed_change(c)));
                }
            }
            lines.push(Line::from(row));
        }
        if let Some(revenue) = r
            .guidance
            .as_ref()
            .and_then(|g| g.revenue.as_deref().map(|v| (g.period.clone(), v)))
        {
            lines.push(Line::from(format!(
                "  Outlook {}: revenue {}",
                revenue.0,
                alphai::short_metric(revenue.1)
            )));
        }
        lines.push(Line::from(format!("  {FULL_READ}")).style(theme.subtle()));
    } else if alphai::is_earnings_filing(a) {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("Earnings read", Style::new().fg(theme.accent)),
            Span::styled(" · press 6", theme.subtle()),
        ]));
    }

    lines.extend(release_also_lines(a, symbol, width as usize, theme));

    let mut details = Vec::new();
    if let Some(category) = &a.enrichment.category {
        details.push(
            crate::category::by_api(category)
                .map_or_else(|| category.replace('_', " "), |c| c.name.to_string()),
        );
    }
    details.push(format!("score {}", a.score()));
    if let Some(n) = a.novelty() {
        details.push(format!("nov {n}"));
    }
    if let Some(n) = a.sources_badge() {
        details.push(format!("{n} outlets"));
    }
    if !a.enrichment.tickers.is_empty() {
        details.push(a.enrichment.tickers.join(", "));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(details.join(" · ")).style(theme.subtle()));

    if let Some(insights) = &a.enrichment.ai_trading_insights {
        // Keep the selected company even if it was fifth or later in the
        // API response. Missing analyses do not consume a display slot.
        let others = insights
            .ticker_analysis
            .iter()
            .filter(|t| t.impact_analysis.is_some())
            .filter(|t| selected.is_none_or(|s| !t.ticker.eq_ignore_ascii_case(&s.ticker)))
            .take(if selected.is_some() { 3 } else { 4 });
        for t in others {
            lines.push(Line::from(""));
            lines.extend(impact_lines(t, theme));
        }

        if let Some(tv) = &insights.news_trading_value {
            let mut parts: Vec<String> = Vec::new();
            if let Some(act) = &tv.actionability_score {
                parts.push(format!("actionability {act}"));
            }
            if let Some(n) = a.novelty() {
                parts.push(format!("novelty {n}"));
            }
            if let Some(t) = &tv.timing_relevance {
                parts.push(format!("timing: {t}"));
            }
            if !parts.is_empty() {
                lines.push(Line::from(""));
                lines.push(section("Trading value", theme));
                lines.push(Line::from(format!("  {}", parts.join(" · "))));
            }
        }
    }

    if let Some(ctx) = &a.enrichment.news_context_enhancement {
        let mut body: Vec<Line> = Vec::new();
        if let Some(b) = &ctx.background_context {
            body.push(Line::from(format!("  {b}")));
        }
        if !ctx.key_entities.is_empty() {
            let entities: Vec<String> = ctx
                .key_entities
                .iter()
                .take(3)
                .map(|e| {
                    let kind = e
                        .kind
                        .as_deref()
                        .map(|k| format!(" ({k})"))
                        .unwrap_or_default();
                    let desc = e
                        .description
                        .as_deref()
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default();
                    format!("{}{kind}{desc}", e.name)
                })
                .collect();
            body.push(Line::from(format!("  entities: {}", entities.join("; "))));
        }
        if let Some(m) = &ctx.market_relevance_summary {
            body.push(Line::from(format!("  market: {m}")));
        }
        if !body.is_empty() {
            lines.push(Line::from(""));
            lines.push(section("Context", theme));
            lines.extend(body);
        }
    }

    if let Some(alt) = a
        .enrichment
        .ai_trading_insights
        .as_ref()
        .and_then(|i| i.alternative_perspectives.as_ref())
    {
        let mut body: Vec<Line> = Vec::new();
        if let Some(c) = &alt.contrarian_view {
            body.push(Line::from(format!("  contrarian: {c}")));
        }
        if let Some(o) = &alt.overlooked_factors {
            body.push(Line::from(format!("  overlooked: {o}")));
        }
        if !body.is_empty() {
            lines.push(Line::from(""));
            lines.push(section("Other views", theme));
            lines.extend(body);
        }
    }

    lines
}

fn impact_lines(t: &TickerAnalysis, theme: &Theme) -> Vec<Line<'static>> {
    let Some(i) = &t.impact_analysis else {
        return Vec::new();
    };
    let mut head = vec![
        Span::styled(t.ticker.clone(), Style::new().fg(theme.accent).bold()),
        Span::styled(" · AI impact", theme.subtle()),
        sentiment_span(i.sentiment.as_deref(), theme),
    ];
    if let Some(c) = &i.confidence {
        head.push(Span::styled(format!(" · {c} confidence"), theme.subtle()));
    }
    let mut lines = vec![Line::from(head)];
    if let Some(text) = i.summary.as_ref().or(i.reasoning.as_ref()) {
        lines.push(Line::from(text.clone()));
    }
    if let Some(p) = &i.price_impact_prediction {
        lines.push(Line::from(format!("Price outlook: {p}")));
    }
    lines
}

/// Facts extracted from Form 4, kept separate from AI interpretation.
fn trade_lines(
    a: &Article,
    extra: Option<&str>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(t) = &a.insider else {
        return extra
            .map(|s| vec![Line::from(s.to_string())])
            .unwrap_or_default();
    };
    let side = t.side.as_deref().unwrap_or("trade");
    let color = match side {
        "buy" => theme.pos,
        "sell" => theme.neg,
        _ => theme.text,
    };
    let mut head = vec![Span::styled(
        side.to_uppercase(),
        Style::new().fg(color).bold(),
    )];
    if let Some(v) = &t.total_value_usd {
        head.push(Span::raw(format!(" {}", alphai::fmt_usd(v))).bold());
    }
    // The sale label, its glyph in the meaning color and its word in a text
    // tier (the warn color does not read as text on light themes). The
    // reason says why on the next line; the 10b5-1 mark stays only where
    // the label does not already say it (a discretionary sale next to a
    // plan tranche).
    let kind = crate::insider_decision::kind(
        t.side.as_deref(),
        t.transaction_code.as_deref(),
        t.decision.as_deref(),
    );
    let labelled = t.decision.is_some();
    if let Some(decision) = t.decision.as_deref() {
        let (glyph_style, word_style) = match kind {
            crate::insider_decision::Kind::Discretionary => (
                Style::new().fg(theme.warn),
                Style::new().fg(theme.text).bold(),
            ),
            crate::insider_decision::Kind::Unclear => {
                (Style::new().fg(theme.text), Style::new().fg(theme.text))
            }
            _ => (theme.subtle(), theme.subtle()),
        };
        head.push(Span::styled(" · ", theme.faint()));
        head.push(Span::styled(
            format!("{} ", crate::insider_decision::glyph(kind)),
            glyph_style,
        ));
        head.push(Span::styled(
            crate::insider_decision::decision_label(decision).into_owned(),
            word_style,
        ));
    }
    if t.is_10b5_1 && (!labelled || kind == crate::insider_decision::Kind::Discretionary) {
        head.push(Span::styled(" · 10b5-1 plan", theme.subtle()));
    }
    let mut lines = vec![Line::from(head)];
    if labelled {
        let why = match t.decision_reason.as_deref() {
            Some(reason) => {
                let short = crate::insider_decision::reason_label(reason);
                match crate::insider_decision::reason_text(reason) {
                    Some(long) => format!("{short}: {long}"),
                    None => short.into_owned(),
                }
            }
            None => "the filing does not let us tell".to_string(),
        };
        // Under its own column when it wraps, like an event's facts.
        lines.extend(hanging("why  ".into(), 5, &why, width, theme));
    }
    if let Some(extra) = extra {
        lines.push(Line::from(extra.to_string()));
    }
    let mut trade = Vec::new();
    if let Some(sh) = &t.shares {
        trade.push(format!("{} sh", alphai::fmt_shares(sh)));
    }
    if let Some(p) = &t.avg_price_usd {
        let price = p
            .parse::<f64>()
            .map(crate::domain::fmt_price)
            .unwrap_or_else(|_| p.clone());
        trade.push(format!("@ ${price}"));
    }
    if let Some(code) = &t.transaction_code {
        trade.push(format!("(code {code})"));
    }
    if !trade.is_empty() {
        lines.push(Line::from(trade.join(" ")));
    }
    let mut when = Vec::new();
    if let Some(d) = &t.transaction_date {
        when.push(d.clone());
    }
    if let Some(form) = &a.original.ownership_form {
        when.push(format!("{form} holdings"));
    }
    if !when.is_empty() {
        lines.push(Line::from(when.join(" · ")).style(theme.subtle()));
    }
    lines
}

/// The corporate event a filing or a release reports, right under its
/// title, where a Form 4 row shows its trade: the type, the stage and the
/// enumerated facts in the heading, who reported it and in what role, then
/// each quoted fact. An 8-K's own summary is often boilerplate, so the
/// event leads. The reporter is always named: the same filing sits in the
/// feed of every company it mentions, and `role` is the reporter's side,
/// not the side of the ticker on screen. An earnings release has no
/// section of its own (its numbers are the earnings read); what it also
/// announced follows the read instead, see `release_also_lines`.
fn event_lines(a: &Article, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let Some(e) = event::shown(a).filter(|e| e.kind != "earnings") else {
        return Vec::new();
    };
    let mut head = vec![event::name(&e.kind).into_owned()];
    head.extend(e.stage.as_deref().map(|s| s.replace('_', " ")));
    head.extend(event::heading_words(e));
    let mut lines = vec![
        Line::from(""),
        section(&format!("Event · {}", head.join(" · ")), theme),
    ];

    let mut by = Vec::new();
    if let Some(reporter) = event::reporter(a) {
        match event::role_phrase(e.role.as_deref()) {
            Some(role) => by.push(format!("reported by {reporter} {role}")),
            None => by.push(format!("reported by {reporter}")),
        }
    }
    if let Some(other) = e.counterparty.as_deref() {
        by.push(format!("other side {other}"));
    }
    lines.push(Line::from(format!("  {}", by.join(" · "))).style(theme.subtle()));

    // Short labels make an aligned table; a long one ("use of proceeds")
    // would push every value right, so its fact runs as prose instead.
    let facts = event::card_facts(e);
    let tabled = |label: &str| label.chars().count() <= TABLE_LABEL_MAX;
    let label_w = facts
        .iter()
        .map(|f| event::fact_label(&f.name))
        .filter(|l| tabled(l))
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    for f in &facts {
        let label = event::fact_label(&f.name);
        let value = event::fact_value(f);
        if tabled(&label) {
            let prefix = format!("  {label:<label_w$}  ");
            let indent = prefix.chars().count();
            lines.extend(hanging(prefix, indent, &value, width, theme));
        } else {
            lines.extend(hanging(format!("  {label}: "), 4, &value, width, theme));
        }
    }
    for x in &e.also {
        let prefix = format!("  {:<label_w$}  ", "also");
        let indent = prefix.chars().count();
        lines.extend(hanging(prefix, indent, &event::also_line(x), width, theme));
    }

    let note = match (e.facts.is_empty(), e.verified) {
        (true, false) => Some("no facts yet · r reloads"),
        (true, true) => None,
        (false, true) => Some("values quoted from the document · type and role read by AI"),
        (false, false) => {
            Some("values quoted from the document, some withheld · type and role read by AI")
        }
    };
    if let Some(note) = note {
        lines.extend(
            hanging("  ".into(), 2, note, width, theme)
                .into_iter()
                .map(|l| l.style(theme.subtle())),
        );
    }
    lines
}

/// Labels up to this long line up in the event's fact table.
const TABLE_LABEL_MAX: usize = 12;

/// `text` after a subtle `prefix`, wrapped by word to `width` with the
/// lines after the first indented by `indent`, so a long value stays in
/// its column. The card's paragraph wrap would restart it at the left
/// edge. Too narrow a card leaves the wrapping to the paragraph.
fn hanging(
    prefix: String,
    indent: usize,
    text: &str,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let first_room = width.saturating_sub(prefix.chars().count());
    let next_room = width.saturating_sub(indent);
    if first_room < 12 || next_room < 12 {
        return vec![Line::from(vec![
            Span::styled(prefix, theme.subtle()),
            Span::raw(text.to_string()),
        ])];
    }
    let mut rows: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let room = if rows.is_empty() {
            first_room
        } else {
            next_room
        };
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > room {
            rows.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    rows.push(line);
    rows.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let lead = if i == 0 {
                Span::styled(prefix.clone(), theme.subtle())
            } else {
                Span::raw(" ".repeat(indent))
            };
            Line::from(vec![lead, Span::raw(row)])
        })
        .collect()
}

/// What an earnings release announced besides its results: a dividend, a
/// buyback, a change to the outlook. Named after the reporter when another
/// company issued the release, so a market roundup tagged with this ticker
/// cannot pass its outlook off as this company's.
fn release_also_lines(
    a: &Article,
    symbol: &str,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(e) = event::shown(a).filter(|e| e.kind == "earnings") else {
        return Vec::new();
    };
    let also = event::release_lines(e);
    if also.is_empty() {
        return Vec::new();
    }
    let head = match event::reporter(a) {
        Some(r) if !r.eq_ignore_ascii_case(symbol) => format!("Also in {r}'s release"),
        _ => "Also in this release".to_string(),
    };
    let mut lines = vec![Line::from(""), section(&head, theme)];
    for line in &also {
        lines.extend(hanging("  ".into(), 4, line, width, theme));
    }
    lines
}

fn section(title: &str, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(
        title.to_string(),
        Style::new().fg(theme.accent),
    ))
}

/// The metrics a card has room for, most reported first. Prefix matching,
/// not `contains`: "Cost of revenue" must not answer for revenue, nor
/// "Basic earnings per share" for the diluted one. Filings that name their
/// lines differently (a bank's net interest income, a REIT's FFO) fall back
/// to whatever the filing itself compared against a prior period.
fn card_metrics(metrics: &[KeyMetric]) -> Vec<&KeyMetric> {
    const PRIORITY: [&str; 8] = [
        "revenue",
        "total net sales",
        "net sales",
        "gross margin",
        "operating income",
        "net income",
        "diluted earnings per share",
        "free cash flow",
    ];
    const CAP: usize = 5;

    let bare = |m: &KeyMetric| {
        let name = m.name.to_lowercase();
        name.strip_prefix("non-gaap ").unwrap_or(&name).to_string()
    };
    let mut picked: Vec<usize> = Vec::new();
    for want in PRIORITY {
        if picked.len() == CAP {
            break;
        }
        if let Some(i) = metrics
            .iter()
            .enumerate()
            .position(|(i, m)| !picked.contains(&i) && bare(m).starts_with(want))
        {
            picked.push(i);
        }
    }
    for (i, m) in metrics.iter().enumerate() {
        if picked.len() == CAP {
            break;
        }
        if !picked.contains(&i) && (m.yoy_change.is_some() || m.qoq_change.is_some()) {
            picked.push(i);
        }
    }
    picked.into_iter().filter_map(|i| metrics.get(i)).collect()
}

/// The verdict word, in the site's colors. The metric changes stay
/// uncolored: whether a rise is good depends on the metric.
fn verdict_span(verdict: &str, theme: &Theme) -> Span<'static> {
    let style = match verdict {
        "strong" | "solid" => Style::new().fg(theme.pos),
        "weak" => Style::new().fg(theme.neg),
        _ => theme.subtle(),
    };
    Span::styled(format!(" {verdict}"), style)
}

fn sentiment_span(sentiment: Option<&str>, theme: &Theme) -> Span<'static> {
    match sentiment {
        Some("positive") => Span::styled(" ▲ positive", Style::new().fg(theme.pos)),
        Some("negative") => Span::styled(" ▼ negative", Style::new().fg(theme.neg)),
        Some(other) => Span::styled(format!(" · {other}"), theme.subtle()),
        None => Span::raw(""),
    }
}

/// Rendered height of `lines` at `width` under character wrapping. `Wrap`
/// breaks on word boundaries, so this slightly overestimates fit; good
/// enough to clamp the scroll.
fn wrapped_height(lines: &[Line], width: u16) -> u16 {
    if width == 0 {
        return 0;
    }
    lines
        .iter()
        .map(|l| ((l.width() as u16).div_ceil(width)).max(1))
        .sum()
}
