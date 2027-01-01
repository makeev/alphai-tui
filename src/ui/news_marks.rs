//! News marks on the price chart: the ticker's scored headlines placed on
//! the candles they were published in, so "why did it move" is answered
//! where the move is, not in another view.
//!
//! The rows come from the news bundle the News and Split views already
//! fetched for that ticker (`App::ticker_articles`), so the marks cost no
//! request and are simply absent until one of those views has loaded the
//! feed. Placement is by publish time, never by arrival: three rows in four
//! reach the feed later than they were published, and a mark that lies
//! about when something happened is worse than no mark at all.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::alphai::Article;
use crate::app::NewsScope;
use crate::domain::{Candle, Interval};
use crate::event;
use crate::theme::Theme;
use crate::ui::{ellipsize, news};

/// Columns the chart needs before its bottom border names the newest mark;
/// narrower than this (the Split view's half-width chart) the marks stand
/// on their own.
const HEADLINE_MIN_WIDTH: u16 = 46;

/// Columns a headline is worth rendering in at all, once the glyph and the
/// age have taken theirs.
const TITLE_MIN_WIDTH: usize = 18;

/// Points a material event of the ticker gets over coverage when the two
/// share a candle (see `place`): a score-6 offering beats a score-7 story
/// about it, not a score-9 one.
const MATERIAL_LEAD: i64 = 2;

/// One placed mark: an article and the chart column it belongs to.
pub(crate) struct Mark<'a> {
    /// Index into the candles the chart actually draws.
    pub col: usize,
    pub article: &'a Article,
    /// The article the reader has open next to the chart.
    pub focused: bool,
    /// No bar covers its time, and this is the first one after it: only the
    /// article in focus is marked that way, and the border says so.
    pub next: bool,
}

/// Where the story in focus is on the loaded bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    /// Published inside this bar.
    Bar(usize),
    /// Published between bars (a closed market, a session the chart leaves
    /// out, a gap in the source): the first bar after it, where the price
    /// could first answer.
    Next(usize),
    /// Newer than the last bar.
    NoneYet,
    /// Older than the first one.
    Older,
}

impl Spot {
    /// Locate against all loaded bars before trimming. A story in the gap
    /// after Friday's close can still point at Monday's first visible bar.
    pub(super) fn in_window(self, cut: usize) -> Self {
        match self {
            Self::Bar(i) => i.checked_sub(cut).map_or(Self::Older, Self::Bar),
            Self::Next(i) => i.checked_sub(cut).map_or(Self::Older, Self::Next),
            other => other,
        }
    }

    pub(crate) fn bar(self) -> Option<usize> {
        match self {
            Self::Bar(i) | Self::Next(i) => Some(i),
            Self::NoneYet | Self::Older => None,
        }
    }

    /// Why there is no mark, in the widest words that fit. They speak of
    /// bars and not of the market: a bar can also be missing because the
    /// feed is late or has a hole in it.
    fn note(self, width: u16) -> Option<&'static str> {
        let forms = match self {
            Self::Bar(_) | Self::Next(_) => return None,
            Self::NoneYet => [" no bar since this story yet ", " no bar yet "],
            Self::Older => [" story is older than this chart ", " older than chart "],
        };
        let room = usize::from(width.saturating_sub(2));
        forms.into_iter().find(|text| text.len() <= room)
    }
}

/// When a bar stops trading: its interval, cut by the end of its session.
/// An hourly bar opened at 15:30 is over at the closing bell, and a daily
/// one does not reach into the next morning.
pub(super) fn end(bar: &Candle, interval: Interval, symbol: &str) -> i64 {
    bar.trading_bounds(symbol, interval).map_or_else(
        || bar.ts.saturating_add(interval.secs()),
        |(bounds, _)| bounds.end,
    )
}

/// None for a story without a parsable time, or a chart without bars.
pub(crate) fn locate(
    a: &Article,
    candles: &[Candle],
    interval: Interval,
    symbol: &str,
) -> Option<Spot> {
    locate_at(a.published()?.timestamp(), candles, interval, symbol)
}

/// Brief events carry their own timestamp without a full news article.
pub(super) fn locate_at(
    ts: i64,
    candles: &[Candle],
    interval: Interval,
    symbol: &str,
) -> Option<Spot> {
    let Some(before) = candles.partition_point(|c| c.ts <= ts).checked_sub(1) else {
        return (!candles.is_empty()).then_some(Spot::Older);
    };
    Some(if ts < end(&candles[before], interval, symbol) {
        Spot::Bar(before)
    } else if before + 1 < candles.len() {
        Spot::Next(before + 1)
    } else {
        Spot::NoneYet
    })
}

/// Marks the story in focus on the first bar after it, over whatever that
/// bar carried.
pub(crate) fn mark_next<'a>(marks: &mut Vec<Mark<'a>>, col: usize, article: &'a Article) {
    marks.retain(|m| m.col != col);
    marks.push(Mark {
        col,
        article,
        focused: true,
        next: true,
    });
}

/// At most one mark per column: the highest-scoring article published
/// inside that candle's slot, the newer one on a tie. A material corporate
/// event the ticker itself reported (an offering, a deal, a dividend cut,
/// see `event::is_material`) counts `MATERIAL_LEAD` points higher: a mark
/// answers "why did it move", the filing is the first-hand answer, and the
/// coverage of it tends to score above the 8-K itself. A lead, not a trump:
/// an officer's appointment does not hide a score-9 story. The article with
/// uid `focus` (the one open in the News card) wins its column outright,
/// since the point of showing it is to find it. Rows older than the
/// first candle on screen are dropped rather than clamped to the left edge,
/// and rows without a parsable timestamp are never placed. A candle ends
/// after its interval, so overnight gaps and missing recent bars cannot
/// pin unrelated news onto the previous candle. The story in focus is held
/// to the closing bell as well: past it `locate` has the next bar, and
/// `mark_next` puts it there.
pub(crate) fn place<'a>(
    articles: impl IntoIterator<Item = &'a Article>,
    candles: &[Candle],
    interval: Interval,
    focus: Option<&str>,
    symbol: &str,
) -> Vec<Mark<'a>> {
    let Some(first) = candles.first() else {
        return Vec::new();
    };
    // Column -> (focused, weight, published, article); the tuple is the
    // tie-break.
    type Slot<'a> = (bool, i64, i64, &'a Article);
    let mut best: Vec<Option<Slot>> = vec![None; candles.len()];
    for a in articles {
        let Some(ts) = a.published().map(|t| t.timestamp()) else {
            continue;
        };
        if ts < first.ts {
            continue;
        }
        let col = candles.partition_point(|c| c.ts <= ts) - 1;
        if ts >= candles[col].ts.saturating_add(interval.secs()) {
            continue;
        }
        let focused = focus.is_some_and(|uid| !uid.is_empty() && a.original.uid == uid);
        if focused && ts >= end(&candles[col], interval, symbol) {
            continue;
        }
        let lead = event::reported_by(a, symbol) && event::shown(a).is_some_and(event::is_material);
        let weight = a.score() + if lead { MATERIAL_LEAD } else { 0 };
        let cand = (focused, weight, ts, a);
        if best[col].is_none_or(|(f, w, at, _)| (f, w, at) < (cand.0, cand.1, cand.2)) {
            best[col] = Some(cand);
        }
    }
    best.into_iter()
        .enumerate()
        .filter_map(|(col, slot)| {
            slot.map(|(focused, _, _, article)| Mark {
                col,
                article,
                focused,
                next: false,
            })
        })
        .collect()
}

/// The mark the bottom border names: the freshest one on screen, which is
/// the "what just happened" a reader looks for.
pub(crate) fn latest<'a, 'm>(marks: &'m [Mark<'a>]) -> Option<&'m Mark<'a>> {
    marks
        .iter()
        .max_by_key(|m| m.article.published().map(|t| t.timestamp()).unwrap_or(0))
}

/// Shape of a mark: the AI sentiment call for this ticker, in the same
/// alphabet the news list's sentiment column uses, solid for coverage and
/// in outline (`△ ▽ ◇`) for a primary document reporting a corporate event
/// of the ticker. The outline says "the filing itself" without giving up
/// the direction.
fn shape(a: &Article, symbol: &str) -> char {
    let filing = event::for_row(a, NewsScope::Ticker, symbol).is_some();
    match (
        news::display_impact(a, symbol).and_then(|i| i.sentiment.as_deref()),
        filing,
    ) {
        (Some("positive"), false) => '▲',
        (Some("negative"), false) => '▼',
        (_, false) => '◆',
        (Some("positive"), true) => '△',
        (Some("negative"), true) => '▽',
        (_, true) => '◇',
    }
}

/// Style of a mark: the accent color, never the sentiment's own green and
/// red. On a price chart those two colors already mean "up" and "down", so
/// a bullish mark drawn in green sinks into the candle it sits on; in the
/// accent it reads as a different kind of thing entirely, which is what it
/// is. The shape carries the sentiment and the weight the relevance score,
/// the same three bands the list's score column uses.
pub(crate) fn style(a: &Article, theme: &Theme) -> Style {
    let style = Style::new().fg(theme.accent);
    match a.score() {
        8..=10 => style.add_modifier(Modifier::BOLD),
        ..=5 => style.add_modifier(Modifier::DIM),
        _ => style,
    }
}

/// Glyph and style of one mark, for the candle chart.
pub(crate) fn glyph(a: &Article, symbol: &str, theme: &Theme) -> (char, Style) {
    (shape(a, symbol), style(a, theme))
}

/// The chart's bottom border while a story in focus has no bar to mark.
pub(crate) fn no_bar(spot: Spot, width: u16, theme: &Theme) -> Option<Line<'static>> {
    Some(Line::styled(spot.note(width)?, theme.subtle()))
}

/// The chart's bottom border: the freshest mark's glyph, age and headline.
/// None when the chart is too narrow to say anything a reader could use.
pub(crate) fn headline(
    mark: &Mark,
    symbol: &str,
    width: u16,
    theme: &Theme,
) -> Option<Line<'static>> {
    if width < HEADLINE_MIN_WIDTH {
        return None;
    }
    let a = mark.article;
    let (ch, style) = glyph(a, symbol, theme);
    let age = a.age(chrono::Utc::now());
    let mut prefix = if age.is_empty() {
        " ".to_string()
    } else {
        format!(" {age} · ")
    };
    // Two columns for the glyph and its space, one for the trailing space,
    // two more for the border corners the title must not run into.
    let room = |prefix: &str| (width as usize).saturating_sub(prefix.chars().count() + 5);
    if mark.next {
        let noted = format!("{prefix}on the next bar · ");
        if room(&noted) >= TITLE_MIN_WIDTH {
            prefix = noted;
        }
    }
    let room = room(&prefix);
    if room < TITLE_MIN_WIDTH {
        return None;
    }
    Some(Line::from(vec![
        Span::styled(format!(" {ch}"), style),
        Span::styled(prefix, theme.subtle()),
        Span::styled(
            ellipsize(&event::chart_title(a, symbol), room),
            theme.subtle(),
        ),
        Span::raw(" "),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candles(start: i64, step: i64, n: usize) -> Vec<Candle> {
        (0..n as i64)
            .map(|i| Candle {
                feed: Default::default(),
                ts: start + i * step,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.5,
                volume: None,
            })
            .collect()
    }

    fn row(ts: i64, score: i64, sentiment: &str) -> Article {
        let published = chrono::DateTime::from_timestamp(ts, 0)
            .unwrap()
            .to_rfc3339();
        serde_json::from_str(&format!(
            r#"{{
              "original": {{"title": "Headline at {ts}", "uid": "u{ts}",
                            "time_published": "{published}"}},
              "enrichment": {{"tickers": ["AAPL"], "relevance_score": {score},
                "ai_trading_insights": {{"ticker_analysis": [
                  {{"ticker": "AAPL", "impact_analysis": {{"sentiment": "{sentiment}"}}}}
                ]}}}}
            }}"#
        ))
        .unwrap()
    }

    #[test]
    fn rows_land_on_the_candle_they_were_published_in() {
        let candles = candles(1_000, 300, 5); // 1000, 1300, 1600, 1900, 2200
        let articles = vec![
            row(1_450, 7, "positive"), // inside candle 1
            row(2_300, 7, "negative"), // after the last candle's open: candle 4
            row(1_000, 7, "neutral"),  // exactly on the first candle
        ];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        let cols: Vec<usize> = marks.iter().map(|m| m.col).collect();
        assert_eq!(cols, vec![0, 1, 4]);
    }

    #[test]
    fn history_older_than_the_window_is_dropped_not_clamped() {
        let candles = candles(1_000, 300, 3);
        let old = [row(900, 9, "positive")];
        let marks = place(&old, &candles, Interval::M5, None, "AAPL");
        assert!(marks.is_empty(), "an older row must not stick to the edge");
    }

    #[test]
    fn news_after_the_last_candle_is_not_pinned_to_old_history() {
        let candles = candles(1_000, 300, 3);
        let articles = vec![row(1_899, 6, "positive"), row(1_900, 9, "negative")];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].article.score(), 6);
    }

    #[test]
    fn news_in_a_session_gap_is_not_assigned_to_the_previous_session() {
        let mut candles = candles(1_000, 300, 2);
        candles.extend(self::candles(90_000, 300, 2));
        let articles = vec![row(2_000, 9, "positive")];
        assert!(place(&articles, &candles, Interval::M5, None, "AAPL").is_empty());
    }

    #[test]
    fn a_story_is_in_a_bar_between_two_or_off_either_end() {
        let mut candles = candles(1_000, 300, 2);
        candles.extend(self::candles(90_000, 300, 2));
        let at = |ts| locate(&row(ts, 5, "neutral"), &candles, Interval::M5, "BTC-USD");
        assert_eq!(at(999), Some(Spot::Older));
        assert_eq!(at(1_000), Some(Spot::Bar(0)));
        assert_eq!(at(1_599), Some(Spot::Bar(1)));
        // The session is over: the next bar is the first of another one.
        assert_eq!(at(1_600), Some(Spot::Next(2)));
        assert_eq!(at(90_599), Some(Spot::Bar(3)));
        assert_eq!(at(90_600), Some(Spot::NoneYet));
        assert_eq!(
            locate(&row(1, 5, "neutral"), &[], Interval::M5, "AAPL"),
            None
        );
        let undated: Article = serde_json::from_str(r#"{"original": {"uid": "u"}}"#).unwrap();
        assert_eq!(locate(&undated, &candles, Interval::M5, "AAPL"), None);
    }

    /// The bell ends a bar before its interval does. News after it, when
    /// most companies report, is about the next bar and not that one.
    #[test]
    fn the_story_in_focus_is_not_on_a_bar_the_bell_has_closed() {
        let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        let bars = |starts: &[&str]| -> Vec<Candle> {
            starts.iter().flat_map(|s| candles(ts(s), 0, 1)).collect()
        };
        // Tuesday and Wednesday, New York time, by the hour and by the day.
        let hours = bars(&[
            "2026-12-08T14:30:00-05:00",
            "2026-12-08T15:30:00-05:00",
            "2026-12-09T09:30:00-05:00",
        ]);
        let days = bars(&["2026-12-08T09:30:00-05:00", "2026-12-09T09:30:00-05:00"]);
        for (at, hour, day) in [
            ("2026-12-08T15:59:00-05:00", Spot::Bar(1), Spot::Bar(0)),
            ("2026-12-08T16:05:00-05:00", Spot::Next(2), Spot::Next(1)),
            ("2026-12-09T07:00:00-05:00", Spot::Next(2), Spot::Next(1)),
            ("2026-12-09T09:45:00-05:00", Spot::Bar(2), Spot::Bar(1)),
        ] {
            let a = [row(ts(at), 7, "positive")];
            for (candles, interval, spot) in
                [(&hours, Interval::M60, hour), (&days, Interval::D1, day)]
            {
                assert_eq!(locate(&a[0], candles, interval, "AAPL"), Some(spot), "{at}");
                // One place at a time: `place` leaves the next bar to `mark_next`.
                let marks = place(&a, candles, interval, Some(&a[0].original.uid), "AAPL");
                let placed = marks.iter().find(|m| m.focused).map(|m| Spot::Bar(m.col));
                assert_eq!(placed, matches!(spot, Spot::Bar(_)).then_some(spot), "{at}");
            }
            // Around the clock there is no bell.
            let open = locate(&a[0], &days, Interval::D1, "BTC-USD");
            assert!(matches!(open, Some(Spot::Bar(_))), "{at}");
        }
    }

    /// The story of the next bar takes the place of what that bar carried.
    #[test]
    fn a_story_put_on_the_next_bar_is_its_only_mark() {
        let bars = candles(1_000, 300, 3);
        let rows = [row(1_350, 9, "negative"), row(1_000, 5, "neutral")];
        let mut marks = place(&rows, &bars, Interval::M5, None, "AAPL");
        let story = row(900, 5, "positive");
        mark_next(&mut marks, 1, &story);
        let mut cols: Vec<_> = marks.iter().map(|m| (m.col, m.focused, m.next)).collect();
        cols.sort_unstable();
        assert_eq!(cols, [(0, false, false), (1, true, true)]);
    }

    #[test]
    fn a_crowded_candle_keeps_its_biggest_story() {
        let candles = candles(1_000, 300, 2);
        let articles = vec![
            row(1_050, 6, "positive"),
            row(1_100, 9, "negative"), // the one that matters
            row(1_200, 6, "neutral"),
        ];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(marks.len(), 1, "one mark per column");
        assert_eq!(marks[0].article.score(), 9);
    }

    #[test]
    fn the_shape_is_the_sentiment_and_the_weight_is_the_score() {
        let theme = Theme::default();
        assert_eq!(glyph(&row(1, 9, "positive"), "AAPL", &theme).0, '▲');
        assert_eq!(glyph(&row(1, 9, "negative"), "AAPL", &theme).0, '▼');
        assert_eq!(glyph(&row(1, 9, "neutral"), "AAPL", &theme).0, '◆');
        let (_, loud) = glyph(&row(1, 9, "positive"), "AAPL", &theme);
        let (_, quiet) = glyph(&row(1, 3, "negative"), "AAPL", &theme);
        assert!(loud.add_modifier.contains(Modifier::BOLD));
        assert!(quiet.add_modifier.contains(Modifier::DIM));
        // The color says "news", not "up" or "down": both marks wear the
        // accent, whichever way their sentiment goes.
        assert_eq!(loud.fg, Some(theme.accent));
        assert_eq!(quiet.fg, Some(theme.accent));
    }

    #[test]
    fn the_headline_yields_on_a_narrow_chart() {
        let candles = candles(1_000, 300, 2);
        let articles = vec![row(1_050, 9, "positive")];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        let mark = latest(&marks).unwrap();
        let theme = Theme::default();
        assert!(headline(mark, "AAPL", 40, &theme).is_none());
        assert!(headline(mark, "AAPL", 80, &theme).is_some());
    }

    fn event_row(ts: i64, score: i64, kind: &str, facts: &[(&str, &str)]) -> Article {
        let mut a = row(ts, score, "positive");
        a.original.source_domain = "sec.gov".into();
        a.event = Some(crate::alphai::CorporateEvent {
            kind: kind.into(),
            facts: facts
                .iter()
                .map(|(n, v)| crate::alphai::EventFact {
                    name: (*n).into(),
                    value: (*v).into(),
                })
                .collect(),
            verified: true,
            ..Default::default()
        });
        a
    }

    #[test]
    fn a_material_event_leads_a_higher_scored_story_in_its_candle() {
        let candles = candles(1_000, 300, 3);
        let articles = vec![
            row(1_350, 8, "positive"),
            event_row(1_400, 6, "offering", &[("gross_proceeds", "$3 billion")]),
        ];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].article.score(), 6);
        assert_eq!(
            shape(marks[0].article, "AAPL"),
            '△',
            "outline, sentiment kept"
        );
    }

    #[test]
    fn a_routine_event_competes_on_score() {
        let candles = candles(1_000, 300, 3);
        let articles = vec![
            row(1_350, 9, "positive"),
            event_row(1_400, 6, "dividend", &[("kind", "regular")]),
        ];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(marks[0].article.score(), 9);
        assert_eq!(shape(marks[0].article, "AAPL"), '▲');
    }

    #[test]
    fn the_lead_does_not_hide_a_much_stronger_story() {
        let candles = candles(1_000, 300, 3);
        let articles = vec![
            row(1_350, 9, "negative"),
            event_row(1_400, 6, "exec_change", &[("person_name", "A B")]),
        ];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(marks[0].article.score(), 9);
    }

    #[test]
    fn another_companys_event_keeps_the_sentiment_shape() {
        let mut a = event_row(1_400, 6, "dividend", &[("kind", "increase")]);
        a.enrichment.tickers = vec!["MSFT".into(), "AAPL".into()];
        assert_eq!(shape(&a, "AAPL"), '▲');
        let candles = candles(1_000, 300, 3);
        let articles = vec![row(1_350, 9, "negative"), a];
        let marks = place(&articles, &candles, Interval::M5, None, "AAPL");
        assert_eq!(
            marks[0].article.score(),
            9,
            "MSFT's dividend is not material to AAPL"
        );
    }
}
