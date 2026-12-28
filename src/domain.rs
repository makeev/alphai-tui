use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// Normalize a user-supplied ticker, without trying to resolve company or
/// index names. Providers still decide whether the ticker is supported.
pub fn normalize_symbol(raw: &str) -> Result<String, String> {
    let symbol = raw.trim().to_uppercase();
    if symbol.is_empty() {
        return Err("type a ticker, e.g. AAPL".into());
    }
    if symbol.chars().any(char::is_whitespace) {
        return Err("use a ticker without spaces, e.g. AAPL".into());
    }
    Ok(symbol)
}

/// History window requested from a data source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Range {
    #[value(name = "1d")]
    D1,
    #[value(name = "5d")]
    D5,
    #[value(name = "1mo")]
    Mo1,
    #[value(name = "3mo")]
    Mo3,
    #[value(name = "6mo")]
    Mo6,
    #[value(name = "1y")]
    Y1,
    #[value(name = "2y")]
    Y2,
}

/// All ranges, shortest first; `fetch_range` picks the smallest that fits.
const RANGES: [Range; 7] = [
    Range::D1,
    Range::D5,
    Range::Mo1,
    Range::Mo3,
    Range::Mo6,
    Range::Y1,
    Range::Y2,
];

impl Range {
    pub fn as_str(&self) -> &'static str {
        match self {
            Range::D1 => "1d",
            Range::D5 => "5d",
            Range::Mo1 => "1mo",
            Range::Mo3 => "3mo",
            Range::Mo6 => "6mo",
            Range::Y1 => "1y",
            Range::Y2 => "2y",
        }
    }

    /// Calendar seconds the range covers. `5d` means 5 trading days (Yahoo's
    /// semantics), which is 7 calendar days.
    pub fn secs(&self) -> i64 {
        const DAY: i64 = 86_400;
        match self {
            Range::D1 => DAY,
            Range::D5 => 7 * DAY,
            Range::Mo1 => 30 * DAY,
            Range::Mo3 => 90 * DAY,
            Range::Mo6 => 180 * DAY,
            Range::Y1 => 365 * DAY,
            Range::Y2 => 730 * DAY,
        }
    }
}

/// Candle granularity requested from a data source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Interval {
    #[value(name = "1m")]
    M1,
    #[value(name = "2m")]
    M2,
    #[value(name = "5m")]
    M5,
    #[value(name = "15m")]
    M15,
    #[value(name = "30m")]
    M30,
    #[value(name = "60m")]
    M60,
    #[value(name = "1d")]
    D1,
}

impl Interval {
    pub fn as_str(&self) -> &'static str {
        match self {
            Interval::M1 => "1m",
            Interval::M2 => "2m",
            Interval::M5 => "5m",
            Interval::M15 => "15m",
            Interval::M30 => "30m",
            Interval::M60 => "60m",
            Interval::D1 => "1d",
        }
    }

    pub fn secs(&self) -> i64 {
        match self {
            Interval::M1 => 60,
            Interval::M2 => 120,
            Interval::M5 => 300,
            Interval::M15 => 900,
            Interval::M30 => 1_800,
            Interval::M60 => 3_600,
            Interval::D1 => 86_400,
        }
    }
}

/// The range to actually request from a data source so that the slowest
/// indicator (the SMA of `slow_bars` periods, configurable via `[chart]`)
/// has a full lookback window behind every candle of the visible `display`
/// range. Candles only exist while the market trades, so the warm-up is
/// scaled from market time to calendar time: ~6.5 trading hours per weekday
/// for intraday bars (factor 6 with margin for holidays), 5 trading days
/// per week for daily bars (factor 1.5). Picks the smallest range that
/// covers display + warm-up; the UI trims rendering back to `display` (see
/// `ui::chart`). Combos too big to warm up fully (e.g. 2y/1d) fall back to
/// the largest range and degrade to an indented SMA, exactly like before.
pub fn fetch_range(display: Range, interval: Interval, slow_bars: usize) -> Range {
    let bars = slow_bars as i64;
    let warmup = match interval {
        Interval::D1 => bars * interval.secs() * 3 / 2,
        _ => bars * interval.secs() * 6,
    };
    let need = display.secs() + warmup;
    RANGES
        .into_iter()
        .find(|r| r.secs() >= need)
        .unwrap_or(Range::Y2)
}

/// Which trading sessions a fetch should bring back candles for.
///
/// Yahoo and Alpaca support both; Finnhub synthesizes its history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sessions {
    #[default]
    Regular,
    Extended,
}

impl Sessions {
    pub fn toggled(self) -> Self {
        match self {
            Sessions::Regular => Sessions::Extended,
            Sessions::Extended => Sessions::Regular,
        }
    }
}

/// Provenance travels with a price/bar, including through caches and mixed
/// feeds. Unknown is reserved for old caches and synthetic test fixtures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceFeed {
    #[default]
    Unknown,
    Iex,
    Sip,
    DelayedSip,
    Yahoo,
    Finnhub,
    Crypto,
    /// Tiingo's consolidated daily bars and official closes, and its
    /// crypto. Its intraday bars and live price are `Iex`.
    Tiingo,
}

impl PriceFeed {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Iex => "IEX",
            Self::Sip => "SIP",
            Self::DelayedSip => "SIP · delayed 15m",
            Self::Yahoo => "Yahoo",
            Self::Finnhub => "Finnhub",
            Self::Crypto => "Alpaca crypto",
            Self::Tiingo => "Tiingo",
        }
    }

    /// `label`, or nothing when it names the data provider (Yahoo, Finnhub,
    /// Alpaca, Tiingo) and `hide_source` is on. IEX and SIP name the market
    /// feed rather than who resold it, so they stay.
    pub fn shown_label(self, hide_source: bool) -> &'static str {
        match self {
            Self::Yahoo | Self::Finnhub | Self::Crypto | Self::Tiingo if hide_source => "",
            _ => self.label(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct QuoteTiming {
    pub regular: Option<i64>,
    /// Start of the minute supplying a fallback regular close. This is a
    /// lower bound for comparing chart prices, never a trade timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regular_bar: Option<i64>,
    pub regular_feed: PriceFeed,
    /// Provider timestamp; the bar start when only an OHLC close is known.
    pub extended: Option<i64>,
    pub extended_feed: PriceFeed,
    /// The extended source's regular close: IEX and consolidated closes
    /// can differ, so a hybrid must not manufacture a percentage at the join.
    pub extended_reference: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: String,
    /// Instrument name when it accompanies the quote; no separate lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The regular session's price: the last trade while the exchange was
    /// open, which is what every view has always shown.
    pub price: f64,
    pub prev_close: Option<f64>,
    pub currency: Option<String>,
    /// Last trade outside the regular session, when the source reports one.
    /// Sources differ in what they can answer here, so it stays optional
    /// everywhere and a view omits its zone when it is None.
    pub extended: Option<f64>,
    #[serde(default)]
    pub timing: QuoteTiming,
    /// 52 week range as (low, high).
    pub fifty_two_week: Option<(f64, f64)>,
    /// The regular session's own (low, high), when the source states it.
    /// Derived from candles otherwise, which stops being the same number
    /// once extended-hours candles are drawn.
    pub day_range: Option<(f64, f64)>,
    /// Regular session volume, in shares.
    pub volume: Option<f64>,
}

impl Quote {
    fn candle_sample(&self, extended: bool) -> (Option<i64>, Option<f64>, PriceFeed) {
        if extended {
            (
                self.timing.extended,
                self.extended,
                self.timing.extended_feed,
            )
        } else {
            (
                self.timing.regular.or(self.timing.regular_bar),
                Some(self.price),
                self.timing.regular_feed,
            )
        }
    }

    pub fn change(&self) -> Option<f64> {
        self.prev_close.map(|pc| self.price - pc)
    }

    pub fn change_pct(&self) -> Option<f64> {
        self.prev_close
            .filter(|pc| *pc != 0.0)
            .map(|pc| (self.price - pc) / pc * 100.0)
    }

    /// A timestamped extended trade remains valid at 0%. Older cache rows
    /// without timing keep their legacy interpretation until a fresh fetch.
    pub fn extended_price(&self) -> Option<f64> {
        self.extended_price_at(chrono::Utc::now())
    }

    pub fn extended_price_at(&self, now: chrono::DateTime<chrono::Utc>) -> Option<f64> {
        let price = self.extended.filter(|p| p.is_finite() && *p > 0.0)?;
        match self.timing.extended {
            Some(ts) => crate::market::extended_window(now)
                .or_else(|| {
                    // During SIP's 15-minute lag after the opening bell,
                    // its latest trade can still belong to today's PRE.
                    let open = crate::market::window_at(now.timestamp())?;
                    if self.timing.extended_feed != PriceFeed::DelayedSip
                        || open.session != crate::market::Session::Open
                        || now.timestamp() >= open.start + 15 * 60
                        || self.timing.regular.is_some_and(|t| t >= open.start)
                    {
                        return None;
                    }
                    crate::market::windows(crate::market::et_date(ts)?)
                        .into_iter()
                        .find(|w| w.session == crate::market::Session::Pre && w.end == open.start)
                })
                .filter(|w| w.start <= ts && ts < w.end && ts <= now.timestamp())
                .map(|_| price),
            None => (price != self.price).then_some(price),
        }
    }

    pub fn extended_reference(&self) -> f64 {
        self.timing.extended_reference.unwrap_or(self.price)
    }

    /// Extended move measured against the regular close, not the previous
    /// one: after hours a reader is asking what the stock did *since* the
    /// bell, which is the convention every broker screen follows.
    pub fn extended_change(&self) -> Option<f64> {
        self.extended_price().map(|e| e - self.extended_reference())
    }

    pub fn extended_change_pct(&self) -> Option<f64> {
        (self.extended_reference() != 0.0)
            .then(|| {
                self.extended_change()
                    .map(|c| c / self.extended_reference() * 100.0)
            })
            .flatten()
    }
}

/// One OHLCV bar; `ts` is epoch seconds.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Candle {
    pub ts: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: Option<f64>,
    #[serde(default)]
    pub feed: PriceFeed,
}

impl Candle {
    fn apply_price(&mut self, price: f64) {
        self.close = price;
        self.high = self.high.max(price);
        self.low = self.low.min(price);
    }

    /// The bar's trading bounds and whether it takes extended-hours prints.
    /// US daily bars can be stamped at midnight or at the opening bell.
    /// Elsewhere the provider's bar start anchors the requested interval.
    pub(crate) fn trading_bounds(
        &self,
        symbol: &str,
        interval: Interval,
    ) -> Option<(std::ops::Range<i64>, bool)> {
        use crate::market::{self, Session};
        let end = self.ts.saturating_add(interval.secs());
        if !market::is_us_equity(symbol) {
            return Some((self.ts..end, false));
        }
        if interval == Interval::D1 {
            let open = market::windows(market::et_date(self.ts)?)
                .into_iter()
                .find(|w| w.session == Session::Open)?;
            return Some((open.start..open.end, false));
        }
        let session = market::window_at(self.ts)?;
        Some((
            self.ts..end.min(session.end),
            session.session != Session::Open,
        ))
    }
}

/// Everything the UI knows about one ticker: latest quote + recent candles.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TickerData {
    pub quote: Quote,
    pub candles: Vec<Candle>,
}

impl TickerData {
    /// Reconcile a forming bar with its last observed range and newest
    /// compatible trade or minute close. After the interval ends on its feed,
    /// the provider's history takes over, including end-of-session corrections.
    /// The caller supplies previous data only for the same source and interval.
    pub fn update_current_bar(&mut self, interval: Interval, now: i64, previous: Option<&Self>) {
        let Some(bar) = self.candles.last_mut() else {
            return;
        };
        if matches!(bar.feed, PriceFeed::Unknown | PriceFeed::Finnhub) {
            return;
        }
        let Some((bounds, extended)) = bar.trading_bounds(&self.quote.symbol, interval) else {
            return;
        };
        let feed_now = if bar.feed == PriceFeed::DelayedSip {
            now.saturating_sub(15 * 60)
        } else {
            now
        };
        if !bounds.contains(&feed_now) {
            return;
        }

        let bar_feed = bar.feed;
        let eligible = |(ts, price, feed): (Option<i64>, Option<f64>, PriceFeed)| {
            let (ts, price) = ts.zip(price)?;
            (feed == bar_feed && bounds.contains(&ts) && ts <= feed_now && price.is_finite())
                .then_some((ts, price))
        };
        let incoming = self.quote.candle_sample(extended);
        let (incoming_ts, _, incoming_feed) = incoming;
        let current = eligible(incoming);
        if let Some((_, price)) = current {
            bar.apply_price(price);
        }
        if let Some(previous) = previous
            && previous.quote.symbol == self.quote.symbol
            && let Some(old) = previous.candles.last()
            && old.ts == bar.ts
            && old.feed == bar.feed
        {
            bar.high = bar.high.max(old.high);
            bar.low = bar.low.min(old.low);
            // A minute's opening timestamp alone cannot place its close
            // after a known trade in that same second.
            let prefer_trade_on_tie = !extended
                && self.quote.timing.regular.is_none()
                && previous.quote.timing.regular.is_some();
            let precedes =
                |new_ts, old_ts| new_ts < old_ts || (new_ts == old_ts && prefer_trade_on_tie);
            if let Some((ts, price)) = eligible(previous.quote.candle_sample(extended))
                && current.is_none_or(|(new_ts, _)| precedes(new_ts, ts))
            {
                bar.apply_price(price);
                // Retain the origin of the newer price for the following
                // poll. A minute's start must never turn into a trade time.
                if incoming_feed == bar.feed
                    && incoming_ts.is_none_or(|new_ts| precedes(new_ts, ts))
                {
                    if extended {
                        self.quote.extended = Some(price);
                        self.quote.timing.extended = Some(ts);
                        self.quote.timing.extended_reference =
                            Some(previous.quote.extended_reference());
                    } else {
                        self.quote.price = price;
                        self.quote.timing.regular = previous.quote.timing.regular;
                        self.quote.timing.regular_bar = previous.quote.timing.regular_bar;
                    }
                }
            }
        }
    }
}

pub fn fmt_price(p: f64) -> String {
    if p.abs() >= 1.0 {
        format!("{p:.2}")
    } else {
        format!("{p:.4}")
    }
}

/// Share counts get long fast, and the volume panel has a price gutter's
/// worth of room: 12.4M, 1.24B, 934K.
pub fn fmt_volume(v: f64) -> String {
    for (unit, scale) in [("B", 1e9), ("M", 1e6), ("K", 1e3)] {
        if v.abs() >= scale {
            let scaled = v / scale;
            return if scaled.abs() >= 100.0 {
                format!("{scaled:.0}{unit}")
            } else {
                format!("{scaled:.1}{unit}")
            };
        }
    }
    format!("{v:.0}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indicators::SMA_SLOW;

    #[test]
    fn ticker_input_preserves_provider_syntax_and_rejects_names() {
        for (raw, want) in [
            (" aapl ", "AAPL"),
            ("^ixic", "^IXIC"),
            ("brk.b", "BRK.B"),
            ("btc-usd", "BTC-USD"),
            ("eurusd=x", "EURUSD=X"),
            ("0700.hk", "0700.HK"),
            ("nasdaq:aapl", "NASDAQ:AAPL"),
        ] {
            assert_eq!(normalize_symbol(raw).unwrap(), want);
        }
        for raw in ["", "  ", "NASDAQ COMPOSITE", "S&P\t500", "ACME\u{a0}CORP"] {
            assert!(normalize_symbol(raw).is_err(), "accepted {raw:?}");
        }
    }

    fn instant(s: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn timestamped_zero_move_is_valid_and_last_friday_is_not_monday_premarket() {
        let mut q = Quote {
            symbol: "AAPL".into(),
            price: 100.0,
            extended: Some(100.0),
            ..Default::default()
        };
        q.timing.extended = Some(instant("2026-09-11T20:41:00Z").timestamp());
        assert_eq!(
            q.extended_price_at(instant("2026-09-12T10:00:00Z")),
            Some(100.0)
        );
        assert_eq!(q.extended_price_at(instant("2026-09-14T08:05:00Z")), None);
        q.timing.extended = Some(instant("2026-09-14T08:01:00Z").timestamp());
        assert_eq!(
            q.extended_price_at(instant("2026-09-14T08:05:00Z")),
            Some(100.0)
        );
        assert_eq!(q.extended_price_at(instant("2026-09-14T13:30:00Z")), None);
        assert_eq!(q.extended_price_at(instant("2026-09-14T08:00:00Z")), None);
    }

    #[test]
    fn delayed_premarket_survives_the_bell_until_regular_data_arrives() {
        let mut q = Quote {
            symbol: "AAPL".into(),
            price: 100.0,
            extended: Some(102.0),
            timing: QuoteTiming {
                extended: Some(instant("2026-09-14T13:20:00Z").timestamp()),
                extended_feed: PriceFeed::DelayedSip,
                ..Default::default()
            },
            ..Default::default()
        };
        let now = instant("2026-09-14T13:35:00Z");
        assert_eq!(q.extended_price_at(now), Some(102.0));
        assert_eq!(q.extended_price_at(instant("2026-09-14T13:45:00Z")), None);
        q.timing.regular = Some(instant("2026-09-14T13:30:01Z").timestamp());
        assert_eq!(q.extended_price_at(now), None);
        q.timing.regular = None;
        q.timing.extended = Some(instant("2026-09-11T13:20:00Z").timestamp());
        assert_eq!(q.extended_price_at(now), None);
    }

    #[test]
    fn only_same_feed_and_same_interval_trades_update_a_bar() {
        let ts = instant("2026-09-14T08:00:00Z").timestamp();
        let mut data = snapshot(
            "AAPL",
            PriceFeed::DelayedSip,
            ts,
            Some(ts - 3 * 86400),
            110.0,
        );
        data.quote.timing.regular_feed = PriceFeed::Iex;
        data.quote.extended = Some(102.0);
        data.quote.timing.extended = Some(ts + 30);
        data.quote.timing.extended_feed = PriceFeed::Iex;
        let mut other_feed = data.clone();
        other_feed.candles[0] = Candle {
            feed: PriceFeed::Iex,
            high: 120.0,
            low: 80.0,
            ..data.candles[0]
        };
        let now = ts + 15 * 60 + 30;
        data.update_current_bar(Interval::M5, now, Some(&other_feed));
        assert_eq!(data.candles[0].close, 100.5, "IEX must not rewrite SIP");
        data.quote.timing.extended_feed = PriceFeed::DelayedSip;
        data.update_current_bar(Interval::M5, now, Some(&other_feed));
        assert_eq!(
            data.candles[0].close, 102.0,
            "the PRE trade updates PRE, not the regular close"
        );
        assert_eq!((data.candles[0].high, data.candles[0].low), (102.0, 99.0));
        let mut late = data.clone();
        late.quote.price = 111.0;
        late.quote.extended = Some(96.0);
        late.quote.timing.extended = Some(ts + 15);
        late.update_current_bar(Interval::M5, now, Some(&data));
        assert_eq!((late.candles[0].low, late.candles[0].close), (96.0, 102.0));
        assert_eq!(
            (late.quote.price, late.quote.extended),
            (111.0, Some(102.0))
        );
        data.quote.extended = Some(105.0);
        data.quote.timing.extended = Some(ts + 301);
        data.update_current_bar(Interval::M5, now, None);
        assert_eq!(
            data.candles[0].close, 102.0,
            "a newer bucket must not revise the old one"
        );
    }

    fn snapshot(
        symbol: &str,
        feed: PriceFeed,
        start: i64,
        trade: Option<i64>,
        price: f64,
    ) -> TickerData {
        TickerData {
            quote: Quote {
                symbol: symbol.into(),
                price,
                timing: QuoteTiming {
                    regular: trade,
                    regular_feed: feed,
                    ..Default::default()
                },
                ..Default::default()
            },
            candles: vec![Candle {
                ts: start,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.5,
                volume: Some(50.0),
                feed,
            }],
        }
    }

    #[test]
    fn partial_and_older_quotes_keep_the_forming_range_and_latest_confirmed_trade() {
        let start = instant("2026-12-07T15:30:00Z").timestamp();
        let mut current = snapshot("CRWV", PriceFeed::Iex, start, Some(start + 10), 104.0);
        current.update_current_bar(Interval::M15, start + 10, None);
        for (elapsed, trade, price, expected) in [
            (20, Some(20), 98.0, (20, 98.0)),
            (30, Some(30), 102.0, (30, 102.0)),
            (40, None, 100.5, (30, 102.0)),
            (50, Some(25), 100.0, (30, 102.0)),
            (55, Some(28), 99.5, (30, 102.0)),
            (60, Some(60), 103.0, (60, 103.0)),
        ] {
            let mut next = snapshot(
                "CRWV",
                PriceFeed::Iex,
                start,
                trade.map(|t| start + t),
                price,
            );
            next.candles[0].volume = None;
            next.update_current_bar(Interval::M15, start + elapsed, Some(&current));
            let bar = &next.candles[0];
            assert_eq!((bar.high, bar.low, bar.close), (104.0, 98.0, expected.1));
            assert_eq!(next.quote.price, expected.1);
            assert_eq!(next.quote.timing.regular, Some(start + expected.0));
            assert!(bar.volume.is_none());
            current = next;
        }
        let mut foreign = snapshot("CRWV", PriceFeed::Iex, start, Some(start + 65), 80.0);
        foreign.quote.timing.regular_feed = PriceFeed::Sip;
        foreign.update_current_bar(Interval::M15, start + 65, Some(&current));
        assert_eq!(
            (foreign.candles[0].low, foreign.candles[0].close),
            (98.0, 103.0)
        );
        assert_eq!(foreign.quote.price, 80.0);
        let mut next_bar = snapshot(
            "CRWV",
            PriceFeed::Iex,
            start + 900,
            Some(start + 901),
            100.0,
        );
        next_bar.update_current_bar(Interval::M15, start + 902, Some(&current));
        assert_eq!(
            (next_bar.candles[0].high, next_bar.candles[0].low),
            (101.0, 99.0)
        );
    }

    #[test]
    fn a_closed_us_bar_accepts_corrected_history_on_its_feeds_clock() {
        // The Friday after Thanksgiving closes at 13:00 ET. Alpaca's daily
        // bar starts at midnight ET; Tiingo stamps daily bars at the open.
        let end = instant("2026-11-27T18:00:00Z").timestamp();
        for (interval, start) in [
            (Interval::M15, end - 900),
            (Interval::M60, end - 1800),
            (Interval::D1, instant("2026-11-27T05:00:00Z").timestamp()),
            (Interval::D1, instant("2026-11-27T14:30:00Z").timestamp()),
        ] {
            for (feed, delay) in [(PriceFeed::Iex, 0), (PriceFeed::DelayedSip, 900)] {
                let mut live = snapshot("CRWV", feed, start, Some(end - 2), 104.0);
                live.update_current_bar(interval, end - 1 + delay, None);
                assert_eq!(
                    (live.candles[0].high, live.candles[0].close),
                    (104.0, 104.0)
                );
                let mut final_bar = snapshot("CRWV", feed, start, Some(end - 2), 104.0);
                final_bar.update_current_bar(interval, end + delay, Some(&live));
                assert_eq!(
                    (final_bar.candles[0].high, final_bar.candles[0].close),
                    (101.0, 100.5)
                );
            }
        }
    }

    #[test]
    fn non_us_daily_bars_use_the_providers_interval() {
        for (symbol, feed, stamp, elapsed) in [
            ("BTC-USD", PriceFeed::Crypto, "2026-09-12T00:00:00Z", 86_399),
            ("VOD.L", PriceFeed::Yahoo, "2026-09-14T07:00:00Z", 3600),
        ] {
            let start = instant(stamp).timestamp();
            let mut live = snapshot(symbol, feed, start, Some(start + elapsed), 104.0);
            live.update_current_bar(Interval::D1, start + elapsed, None);
            assert_eq!(live.candles[0].close, 104.0);
            let mut closed = snapshot(symbol, feed, start, Some(start + elapsed), 104.0);
            closed.update_current_bar(Interval::D1, start + 86_400, Some(&live));
            assert_eq!(closed.candles[0].close, 100.5);
        }
    }

    /// Short enough for the price gutter at every magnitude a share count
    /// reaches, and never wider than a price label.
    #[test]
    fn fmt_volume_scales_by_magnitude() {
        assert_eq!(fmt_volume(0.0), "0");
        assert_eq!(fmt_volume(934.0), "934");
        assert_eq!(fmt_volume(12_400.0), "12.4K");
        assert_eq!(fmt_volume(934_000.0), "934K");
        assert_eq!(fmt_volume(12_400_000.0), "12.4M");
        assert_eq!(fmt_volume(1_240_000_000.0), "1.2B");
        assert!(fmt_volume(999_999_999_999.0).chars().count() <= 5);
    }

    /// Every `t`-cycle preset must fetch enough history for a full SMA100
    /// warm-up behind its visible window.
    #[test]
    fn fetch_range_covers_presets() {
        assert_eq!(fetch_range(Range::D1, Interval::M5, SMA_SLOW), Range::D5);
        assert_eq!(fetch_range(Range::D5, Interval::M15, SMA_SLOW), Range::Mo1);
        assert_eq!(fetch_range(Range::Mo1, Interval::M60, SMA_SLOW), Range::Mo3);
        assert_eq!(fetch_range(Range::Mo6, Interval::D1, SMA_SLOW), Range::Y1);
        assert_eq!(fetch_range(Range::Y1, Interval::D1, SMA_SLOW), Range::Y2);
    }

    #[test]
    fn fetch_range_odd_combos() {
        // CLI-only combos still get the smallest range that fits.
        assert_eq!(fetch_range(Range::D1, Interval::M1, SMA_SLOW), Range::D5);
        assert_eq!(fetch_range(Range::Mo3, Interval::M5, SMA_SLOW), Range::Mo6);
        // Nothing bigger than 2y exists: degrade gracefully.
        assert_eq!(fetch_range(Range::Y2, Interval::D1, SMA_SLOW), Range::Y2);
    }

    /// A configured slow period scales the warm-up: a slower SMA widens the
    /// over-fetch for the same visible window.
    #[test]
    fn fetch_range_scales_with_the_slow_period() {
        assert_eq!(fetch_range(Range::D1, Interval::M5, 400), Range::Mo1);
        assert_eq!(fetch_range(Range::Mo6, Interval::D1, 200), Range::Y2);
    }

    #[test]
    fn range_secs_ascending() {
        assert!(RANGES.windows(2).all(|w| w[0].secs() < w[1].secs()));
    }
}
