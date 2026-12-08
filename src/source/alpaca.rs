use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{SecondsFormat, Utc};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderValue};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::domain::{Candle, Interval, PriceFeed, Quote, QuoteTiming, Range, Sessions, TickerData};
use crate::market;
use crate::source::{
    DataSource, candle_from_ohlc, extended, http, normalize_sessions, sort_ascending,
};

pub const DEFAULT_DATA_URL: &str = "https://data.alpaca.markets";

/// The stock feed, from `ALPACA_FEED`: `iex` unless set. Passed explicitly
/// on every stock request so behavior is deterministic: the API default
/// depends on the account's data plan.
pub fn feed() -> String {
    std::env::var("ALPACA_FEED")
        .ok()
        .filter(|f| !f.trim().is_empty())
        .unwrap_or_else(|| "iex".to_string())
}

/// Alpaca Market Data API: the free Basic plan gives realtime IEX quotes and
/// real historical bars, so charts are full from the first poll (unlike the
/// Finnhub free tier where history accrues over the session). Crypto pairs
/// in Yahoo form (`BTC-USD`) are routed to the separate v1beta3 crypto
/// endpoints. Two requests per symbol per poll (snapshot + bars); Basic
/// allows 200 req/min. Pre and post market on the IEX feed come from the
/// consolidated tape through `extended::Borrowed`, which asks `consolidated`.
pub struct Alpaca {
    client: reqwest::Client,
    base: String,
    feed: String,
    /// Consolidated daily bars (see `daily_consolidated`).
    daily: Mutex<extended::Cache>,
    /// The key's per-minute budget, as the answers report it.
    meter: http::Meter,
}

impl Alpaca {
    pub fn new(key_id: String, secret: String) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert(
            "APCA-API-KEY-ID",
            HeaderValue::from_str(&key_id).context("invalid Alpaca key id")?,
        );
        headers.insert(
            "APCA-API-SECRET-KEY",
            HeaderValue::from_str(&secret).context("invalid Alpaca secret")?,
        );
        let client = http::client_with(http::APP_UA, Some(headers))?;
        let base = std::env::var("ALPACA_DATA_URL")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_DATA_URL.to_string());
        Ok(Self {
            client,
            base,
            feed: feed(),
            daily: Mutex::new(extended::Cache::default()),
            meter: http::Meter::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn test_at(base: String, feed: &str) -> Self {
        Self {
            client: http::client().unwrap(),
            base,
            feed: feed.into(),
            daily: Mutex::new(extended::Cache::default()),
            meter: http::Meter::default(),
        }
    }

    /// The consolidated tape's quote and bars for one symbol, 15 minutes
    /// behind: what `extended::Borrowed` puts under an IEX price source.
    /// `until` pages the bars back that far (see `bars_pages`).
    pub(super) async fn consolidated(
        &self,
        symbol: &str,
        interval: Interval,
        start: &str,
        until: Option<i64>,
    ) -> (Result<Quote>, Result<(Vec<Candle>, bool)>) {
        self.stock_parts(symbol, interval, start, "delayed_sip", until)
            .await
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let url = format!("{}{}", self.base, path);
        http::get_json(
            &self.client,
            "alpaca",
            &url,
            query,
            error_message,
            &self.meter,
        )
        .await
    }

    /// One bars request, newest first, followed through its pages while the
    /// oldest bar is still newer than `until`. Alpaca sizes a page by the
    /// minute bars behind it (about 10,000, so two weeks of a liquid name's
    /// extended hours or four of its regular sessions) and `limit` cannot
    /// raise that; the token is the only way further back. A page failing
    /// after the first keeps what came before it, and the flag says whether
    /// the walk got as far as it meant to (false only for such a failure),
    /// so the caller knows to walk it again.
    async fn bars_pages(
        &self,
        path: &str,
        query: &[(&str, &str)],
        until: Option<i64>,
    ) -> Result<(Vec<AlpacaBar>, bool)> {
        let mut all = Vec::new();
        let mut token: Option<String> = None;
        let mut complete = true;
        for _ in 0..MAX_BARS_PAGES {
            let page_token = token.take();
            let mut query = query.to_vec();
            if let Some(t) = page_token.as_deref() {
                query.push(("page_token", t));
            }
            let page = match self.get_json::<StockBars>(path, &query).await {
                Ok(page) => page,
                Err(e) if all.is_empty() => return Err(e),
                Err(_) => {
                    complete = false;
                    break;
                }
            };
            let bars = page.bars.unwrap_or_default();
            let oldest = bars
                .last()
                .and_then(|b| chrono::DateTime::parse_from_rfc3339(&b.t).ok())
                .map(|t| t.timestamp());
            all.extend(bars);
            token = page.next_page_token.filter(|t| !t.is_empty());
            match (&token, until, oldest) {
                (Some(_), Some(until), Some(oldest)) if oldest > until => {}
                _ => break,
            }
        }
        Ok((all, complete))
    }

    async fn stock_parts(
        &self,
        symbol: &str,
        interval: Interval,
        start: &str,
        feed: &str,
        until: Option<i64>,
    ) -> (Result<Quote>, Result<(Vec<Candle>, bool)>) {
        let snapshot_path = format!("/v2/stocks/{symbol}/snapshot");
        let snapshot_query = [("feed", feed)];
        // The historical endpoint calls delayed SIP `sip`. Set its end
        // explicitly so paid accounts also match the delayed snapshot.
        let bars_feed = if feed == "delayed_sip" { "sip" } else { feed };
        let bars_path = format!("/v2/stocks/{symbol}/bars");
        // An API hour straddles 09:30. Fetch halves and aggregate inside
        // sessions, preserving the opening half hour in regular-only mode.
        let raw_interval = if interval == Interval::M60 {
            Interval::M30
        } else {
            interval
        };
        let mut bars_query = vec![
            ("timeframe", timeframe(raw_interval)),
            ("start", start),
            ("limit", "10000"),
            ("sort", "desc"),
            ("adjustment", "split"),
            ("feed", bars_feed),
        ];
        let delayed_end = (Utc::now() - chrono::Duration::minutes(15))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if feed == "delayed_sip" {
            bars_query.push(("end", delayed_end.as_str()));
        }
        let (snapshot, bars) = tokio::join!(
            self.get_json::<Snapshot>(&snapshot_path, &snapshot_query),
            self.bars_pages(&bars_path, &bars_query, until),
        );
        let provenance = match feed {
            "iex" => PriceFeed::Iex,
            "delayed_sip" => PriceFeed::DelayedSip,
            _ => PriceFeed::Sip,
        };
        let quote = snapshot.and_then(|snap| {
            let mut q = quote_from_snapshot(symbol, &snap, feed != "iex")?;
            q.timing.regular_feed = provenance;
            q.timing.extended_feed = provenance;
            Ok(q)
        });
        let candles = bars.map(|(bars, complete)| {
            let mut candles = candles_from_desc(bars);
            for c in &mut candles {
                c.feed = provenance;
            }
            (
                normalize_sessions(candles, symbol, interval, Sessions::Extended),
                complete,
            )
        });
        (quote, candles)
    }

    async fn fetch_stock(
        &self,
        symbol: &str,
        range: Range,
        interval: Interval,
        sessions: Sessions,
        start: &str,
    ) -> Result<TickerData> {
        // The IEX series stays one page: it is fetched every poll, and its
        // page already outlasts the chart's history window.
        let iex_daily =
            self.feed == "iex" && interval == Interval::D1 && market::is_us_equity(symbol);
        let now = Utc::now();
        let ((quote, candles), daily) = tokio::join!(
            self.stock_parts(symbol, interval, start, &self.feed, None),
            async {
                if iex_daily {
                    self.daily_consolidated(symbol, range, start, now).await
                } else {
                    Vec::new()
                }
            },
        );
        let mut data = TickerData {
            quote: quote?,
            candles: candles?.0,
        };
        extended::consolidate_daily(&mut data.candles, &daily, now);
        data.candles = normalize_sessions(data.candles, symbol, interval, sessions);
        Ok(data)
    }

    /// Consolidated daily bars behind an IEX daily chart (see
    /// `extended::consolidate_daily`). One request, refreshed at most once
    /// a minute per ticker and window; a single page covers two years of
    /// daily bars. A refusal keeps the last good answer, and with none the
    /// chart keeps IEX's own bars and says so.
    async fn daily_consolidated(
        &self,
        symbol: &str,
        range: Range,
        start: &str,
        now: chrono::DateTime<Utc>,
    ) -> Vec<Candle> {
        let key = format!("{symbol}:{}:1d:sip", range.as_str());
        let (cached, due) = self.daily.lock().unwrap().begin(&key, Instant::now());
        if !due {
            return cached.candles;
        }
        let end = (now - chrono::Duration::minutes(15)).to_rfc3339_opts(SecondsFormat::Secs, true);
        let query = [
            ("timeframe", "1Day"),
            ("start", start),
            ("end", end.as_str()),
            ("limit", "10000"),
            ("sort", "desc"),
            ("adjustment", "split"),
            ("feed", "sip"),
        ];
        let path = format!("/v2/stocks/{symbol}/bars");
        let (data, retry) = match self.get_json::<StockBars>(&path, &query).await {
            Ok(page) => {
                let mut candles = candles_from_desc(page.bars.unwrap_or_default());
                for c in &mut candles {
                    c.feed = PriceFeed::DelayedSip;
                }
                let data = extended::Supplement {
                    candles,
                    ..Default::default()
                };
                (data, None)
            }
            Err(_) => {
                let retry = cached
                    .candles
                    .is_empty()
                    .then(|| Instant::now() + extended::RETRY);
                (cached, retry)
            }
        };
        self.daily.lock().unwrap().finish(&key, data.clone(), retry);
        data.candles
    }

    async fn fetch_crypto(
        &self,
        symbol: &str,
        pair: &str,
        timeframe: &str,
        start: &str,
    ) -> Result<TickerData> {
        let snapshots_query = [("symbols", pair)];
        let bars_query = [
            ("symbols", pair),
            ("timeframe", timeframe),
            ("start", start),
            ("limit", "10000"),
            ("sort", "desc"),
        ];
        let (snapshots, bars) = tokio::join!(
            self.get_json::<CryptoSnapshots>("/v1beta3/crypto/us/snapshots", &snapshots_query),
            self.get_json::<CryptoBars>("/v1beta3/crypto/us/bars", &bars_query),
        );
        let snap = snapshots?
            .snapshots
            .unwrap_or_default()
            .remove(pair)
            .ok_or_else(|| http::unknown_symbol(symbol, None))?;
        let bars = bars?
            .bars
            .unwrap_or_default()
            .remove(pair)
            .unwrap_or_default();
        let mut quote = quote_from_snapshot(symbol, &snap, false)?;
        quote.timing.regular_feed = PriceFeed::Crypto;
        let mut candles = candles_from_desc(bars);
        for c in &mut candles {
            c.feed = PriceFeed::Crypto;
        }
        Ok(TickerData { quote, candles })
    }
}

#[async_trait]
impl DataSource for Alpaca {
    fn name(&self) -> &'static str {
        "alpaca"
    }

    /// Only the delayed SIP feed is behind: IEX is real time (on IEX
    /// volume alone) and full SIP is real time on a paid plan.
    fn delay_note(&self) -> Option<&'static str> {
        (self.feed == "delayed_sip").then_some("delayed 15m")
    }

    fn budget(&self) -> Option<http::Budget> {
        self.meter.get()
    }

    async fn fetch(
        &self,
        symbol: &str,
        range: Range,
        interval: Interval,
        sessions: Sessions,
    ) -> Result<TickerData> {
        let timeframe = timeframe(interval);
        let start = (Utc::now() - chrono::Duration::seconds(range.secs()))
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        match crypto_pair(symbol) {
            Some(pair) => self.fetch_crypto(symbol, &pair, timeframe, &start).await,
            None => {
                self.fetch_stock(symbol, range, interval, sessions, &start)
                    .await
            }
        }
    }
}

/// `BTC-USD` (Yahoo convention, used across the app) -> `BTC/USD` (Alpaca
/// crypto pair). Non-crypto symbols return None and go to the stock endpoints.
fn crypto_pair(symbol: &str) -> Option<String> {
    let base = symbol.strip_suffix("-USD")?;
    if base.is_empty() {
        return None;
    }
    Some(format!("{base}/USD"))
}

fn timeframe(interval: Interval) -> &'static str {
    match interval {
        Interval::M1 => "1Min",
        Interval::M2 => "2Min",
        Interval::M5 => "5Min",
        Interval::M15 => "15Min",
        Interval::M30 => "30Min",
        Interval::M60 => "1Hour",
        Interval::D1 => "1Day",
    }
}

/// Price fallback chain for thin IEX data: illiquid names may have no
/// `latestTrade`, so fall through to the latest minute bar, then the daily
/// bar. A snapshot with none of them is an unknown or dead symbol.
///
/// IEX reports extended-hours trades, so `latestTrade` outside the regular
/// session is a pre or post market print. Those are split out rather than
/// shown as *the* price: quoting the last trade whenever it happened made
/// this source disagree with yahoo after the bell, and with the way every
/// broker screen reads, where the headline number stays the regular close
/// and the extended move sits beside it.
/// `whole_market_volume` says whether the snapshot's share count is the
/// market's or one venue's. It is the market's only on a SIP feed: IEX is a
/// single exchange carrying a few percent of the tape, so reporting its
/// daily bar as "volume" would understate AAPL by a factor of twenty five
/// (measured 2026-09-09: 2.46M against a consolidated 64.9M). Alpaca's
/// crypto venue is its own book for the same reason.
fn quote_from_snapshot(symbol: &str, snap: &Snapshot, whole_market_volume: bool) -> Result<Quote> {
    let close = |bar: &Option<AlpacaBar>| bar.as_ref().and_then(|b| b.c);
    let timestamp = |raw: &str| {
        chrono::DateTime::parse_from_rfc3339(raw)
            .ok()
            .map(|t| t.timestamp())
    };
    let us_equity = market::is_us_equity(symbol);
    let latest = snap.latest_trade.as_ref().and_then(|t| t.p);
    let latest_ts = snap
        .latest_trade
        .as_ref()
        .filter(|t| t.p.is_some())
        .and_then(|t| t.t.as_deref())
        .and_then(timestamp);
    let extended_now = us_equity
        && latest_ts
            .and_then(market::window_at)
            .is_some_and(|w| matches!(w.session, market::Session::Pre | market::Session::Post));

    let regular_minute = || {
        let bar = snap.minute_bar.as_ref()?;
        let ts = timestamp(&bar.t);
        if us_equity
            && ts.is_some_and(|t| {
                market::window_at(t).is_none_or(|w| w.session != market::Session::Open)
            })
        {
            return None;
        }
        Some((bar.c?, ts))
    };
    // Outside the regular session the daily bar is the session's own close,
    // which is exactly the headline number; the late print becomes the
    // extended one. Crypto never lands here: it has no session to be
    // outside of, so `clock_at` leaves it on the regular path.
    let regular = if extended_now {
        close(&snap.daily_bar)
            .map(|price| (price, None))
            .or_else(regular_minute)
            .or_else(|| latest.map(|price| (price, None)))
    } else {
        latest
            .map(|price| (price, None))
            .or_else(regular_minute)
            .or_else(|| close(&snap.daily_bar).map(|price| (price, None)))
            // Thin snapshots may contain only an extended-hours minute.
            // Keep its price available without dating a regular trade or bar.
            .or_else(|| close(&snap.minute_bar).map(|price| (price, None)))
    };
    let Some((price, regular_bar)) = regular else {
        return Err(http::unknown_symbol(symbol, None));
    };
    Ok(Quote {
        symbol: symbol.to_string(),
        name: None,
        price,
        prev_close: close(&snap.prev_daily_bar),
        // Both endpoint families quote in USD; the API reports no currency.
        currency: Some("USD".into()),
        extended: extended_now.then_some(latest).flatten(),
        timing: QuoteTiming {
            regular: if extended_now { None } else { latest_ts },
            regular_bar,
            extended: extended_now.then_some(latest_ts).flatten(),
            extended_reference: extended_now.then_some(price),
            ..Default::default()
        },
        // The snapshot carries no 52 week range.
        fifty_two_week: None,
        // Daily price OHLC excludes extended-hours trades on SIP and IEX.
        day_range: snap.daily_bar.as_ref().and_then(|b| b.l.zip(b.h)),
        volume: whole_market_volume
            .then(|| snap.daily_bar.as_ref().and_then(|b| b.v))
            .flatten(),
    })
}

/// Bars arrive newest-first (`sort=desc`); the UI assumes ascending ts.
/// Bars without a parseable timestamp or a close are dropped.
fn candles_from_desc(bars: Vec<AlpacaBar>) -> Vec<Candle> {
    let mut candles: Vec<Candle> = bars
        .into_iter()
        .filter_map(|b| {
            let ts = chrono::DateTime::parse_from_rfc3339(&b.t).ok()?.timestamp();
            candle_from_ohlc(ts, b.o, b.h, b.l, b.c, b.v)
        })
        .collect();
    sort_ascending(&mut candles);
    candles
}

fn error_message(status: StatusCode, body: &str) -> String {
    // Bad keys answer 401 with an nginx HTML page: body_message returns None
    // there and the snippet fallback keeps the raw noise out of the 401 arm.
    let msg = http::body_message(body).unwrap_or_else(|| http::snippet(body));
    // The data-plan error ("subscription does not permit querying recent SIP
    // data") comes back as 403 from snapshots and 422 from other endpoints;
    // it must not be mistaken for a bad key. The message itself is clear,
    // just add the way out.
    if msg.to_lowercase().contains("subscription") {
        return format!("{msg} (free plan uses ALPACA_FEED=iex)");
    }
    match status.as_u16() {
        401 | 403 => "invalid Alpaca key id or secret, press s to update them \
             (free keys: alpaca.markets)"
            .into(),
        429 => http::rate_limit_msg("Alpaca rate limit hit (200 req/min on the free plan)"),
        _ => format!("Alpaca API {status}: {msg}"),
    }
}

// ---------------------------------------------------------------------------
// API shapes (tolerant subset). Stock and crypto bars/snapshots share the
// same inner fields; only the wrappers differ (stocks: flat snapshot and a
// bar array; crypto: maps keyed by pair).

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Snapshot {
    latest_trade: Option<Trade>,
    minute_bar: Option<AlpacaBar>,
    daily_bar: Option<AlpacaBar>,
    prev_daily_bar: Option<AlpacaBar>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Trade {
    p: Option<f64>,
    /// RFC 3339 print time, which is what says whether the trade landed
    /// inside the regular session or after it.
    t: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AlpacaBar {
    t: String,
    o: Option<f64>,
    h: Option<f64>,
    l: Option<f64>,
    c: Option<f64>,
    v: Option<f64>,
}

/// `bars` is `null` (not `[]`) when the window has no data.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StockBars {
    bars: Option<Vec<AlpacaBar>>,
    next_page_token: Option<String>,
}

/// Pages one bars request may follow (see `Alpaca::bars_pages`). Three
/// reach the four regular weeks an IEX page spans for a liquid name.
const MAX_BARS_PAGES: usize = 4;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CryptoSnapshots {
    snapshots: Option<HashMap<String, Snapshot>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CryptoBars {
    bars: Option<HashMap<String, Vec<AlpacaBar>>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bars pages follow `next_page_token` only as far back as asked:
    /// a target inside the first page costs one request, an older one
    /// follows the token, and no target means the newest page alone. A page
    /// refused on the way keeps the bars before it but reports the walk as
    /// unfinished, so the older sessions are asked for again.
    #[tokio::test]
    async fn bars_pages_follow_the_token_back_to_the_target() {
        use serde_json::json;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            for _ in 0..6 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut byte = [0; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                }
                let text = String::from_utf8(request).unwrap();
                let path = text.split_whitespace().nth(1).unwrap().to_string();
                // Not a retried status, so the refusal costs one request.
                let refused = path.contains("page_token=p2") && path.contains("15Min");
                let body = if refused {
                    json!({"message":"refused"})
                } else if path.contains("page_token=p2") {
                    json!({"bars":[{"t":"2026-09-10T13:30:00Z","c":1.0}],"next_page_token":null})
                } else {
                    json!({"bars":[{"t":"2026-09-16T13:30:00Z","c":2.0},{"t":"2026-09-15T13:30:00Z","c":1.5}],
                           "next_page_token":"p2"})
                }
                .to_string();
                let status = if refused { "404 Not Found" } else { "200 OK" };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
                paths.push(path);
            }
            paths
        });
        let source = Alpaca::test_at(base, "iex");
        let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        let path = "/v2/stocks/AAPL/bars";
        let query = [("timeframe", "5Min"), ("sort", "desc")];
        let (newest, complete) = source.bars_pages(path, &query, None).await.unwrap();
        assert_eq!((newest.len(), complete), (2, true));
        let (covered, complete) = source
            .bars_pages(path, &query, Some(at("2026-09-15T13:30:00Z")))
            .await
            .unwrap();
        assert_eq!((covered.len(), complete), (2, true));
        let (deeper, complete) = source
            .bars_pages(path, &query, Some(at("2026-09-12T13:30:00Z")))
            .await
            .unwrap();
        assert_eq!((deeper.len(), complete), (3, true));
        assert_eq!(deeper[2].t, "2026-09-10T13:30:00Z");
        let refused = [("timeframe", "15Min"), ("sort", "desc")];
        let (kept, complete) = source
            .bars_pages(path, &refused, Some(at("2026-09-12T13:30:00Z")))
            .await
            .unwrap();
        assert_eq!((kept.len(), complete), (2, false));
        let paths = tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paths.len(), 6);
        assert!(
            paths[..3].iter().all(|p| !p.contains("page_token")),
            "{paths:?}"
        );
        assert!(paths[3].contains("page_token=p2"), "{paths:?}");
        assert!(paths[3].contains("sort=desc"), "the page keeps the query");
    }

    #[test]
    fn interval_to_timeframe() {
        assert_eq!(timeframe(Interval::M1), "1Min");
        assert_eq!(timeframe(Interval::M2), "2Min");
        assert_eq!(timeframe(Interval::M5), "5Min");
        assert_eq!(timeframe(Interval::M15), "15Min");
        assert_eq!(timeframe(Interval::M30), "30Min");
        assert_eq!(timeframe(Interval::M60), "1Hour");
        assert_eq!(timeframe(Interval::D1), "1Day");
    }

    #[test]
    fn crypto_pair_detection() {
        assert_eq!(crypto_pair("BTC-USD").as_deref(), Some("BTC/USD"));
        assert_eq!(crypto_pair("SOL-USD").as_deref(), Some("SOL/USD"));
        assert_eq!(crypto_pair("AAPL"), None);
        assert_eq!(crypto_pair("-USD"), None);
    }

    const SNAPSHOT_FULL: &str = r#"{
      "symbol": "AAPL",
      "latestTrade": {"t": "2026-07-10T15:59:58Z", "x": "V", "p": 214.53, "s": 100},
      "latestQuote": {"t": "2026-07-10T15:59:59Z", "bp": 214.5, "ap": 214.55},
      "minuteBar": {"t": "2026-07-10T15:59:00Z", "o": 214.4, "h": 214.6, "l": 214.3, "c": 214.5, "v": 12000},
      "dailyBar": {"t": "2026-07-10T04:00:00Z", "o": 212.0, "h": 215.0, "l": 211.5, "c": 214.5, "v": 5000000},
      "prevDailyBar": {"t": "2026-07-09T04:00:00Z", "o": 210.0, "h": 212.5, "l": 209.0, "c": 210.4, "v": 4800000}
    }"#;

    #[test]
    fn quote_uses_latest_trade() {
        let snap: Snapshot = serde_json::from_str(SNAPSHOT_FULL).unwrap();
        let q = quote_from_snapshot("AAPL", &snap, true).unwrap();
        assert_eq!(q.price, 214.53);
        assert_eq!(q.prev_close, Some(210.4));
        assert_eq!(q.currency.as_deref(), Some("USD"));
        assert_eq!(q.symbol, "AAPL");
    }

    /// A print after the closing bell is the extended one, not the price.
    /// Quoting the last trade whenever it happened made this source read
    /// differently from yahoo after hours, and hid the fact that the
    /// regular session had already closed lower.
    #[test]
    fn a_late_print_becomes_the_extended_quote() {
        let raw = r#"{
          "symbol": "AAPL",
          "latestTrade": {"t": "2026-07-10T22:30:00Z", "p": 216.9},
          "dailyBar": {"t": "2026-07-10T04:00:00Z", "o": 212.0, "h": 215.0, "l": 211.5, "c": 214.5, "v": 5000000},
          "prevDailyBar": {"t": "2026-07-09T04:00:00Z", "o": 210.0, "h": 212.5, "l": 209.0, "c": 210.4, "v": 4800000}
        }"#;
        let snap: Snapshot = serde_json::from_str(raw).unwrap();
        let q = quote_from_snapshot("AAPL", &snap, true).unwrap();
        // 22:30 UTC is 18:30 in New York: inside the post session.
        assert_eq!(q.price, 214.5, "headline price stays the regular close");
        assert_eq!(q.extended, Some(216.9));
        let at = chrono::DateTime::parse_from_rfc3339("2026-07-10T22:31:00Z")
            .unwrap()
            .to_utc();
        assert!((q.extended_price_at(at).unwrap() - q.extended_reference() - 2.4).abs() < 1e-9);
    }

    /// One venue's share count is not the market's, and IEX carries a few
    /// percent of the tape.
    #[test]
    fn single_venue_volume_is_withheld() {
        let snap: Snapshot = serde_json::from_str(SNAPSHOT_FULL).unwrap();
        assert_eq!(
            quote_from_snapshot("AAPL", &snap, false).unwrap().volume,
            None
        );
        assert_eq!(
            quote_from_snapshot("AAPL", &snap, true).unwrap().volume,
            Some(5_000_000.0)
        );
    }

    #[test]
    fn quote_falls_back_to_daily_bar() {
        let raw = r#"{
          "symbol": "THIN",
          "dailyBar": {"t": "2026-07-10T04:00:00Z", "o": 9.0, "h": 10.0, "l": 8.5, "c": 9.8, "v": 300}
        }"#;
        let snap: Snapshot = serde_json::from_str(raw).unwrap();
        let q = quote_from_snapshot("THIN", &snap, true).unwrap();
        assert_eq!(q.price, 9.8);
        assert_eq!(q.prev_close, None);
    }

    #[test]
    fn a_newer_minute_close_updates_the_chart_without_becoming_a_trade() {
        let start = 1_796_657_400; // 2026-12-07 10:30 ET
        let now = chrono::DateTime::from_timestamp(start + 300, 0).unwrap();
        let update = |wire: &str, previous: Option<&TickerData>| {
            let snap: Snapshot = serde_json::from_str(wire).unwrap();
            let mut quote = quote_from_snapshot("CRWV", &snap, false).unwrap();
            quote.timing.regular_feed = PriceFeed::Iex;
            let mut data = TickerData {
                quote,
                candles: vec![Candle {
                    ts: start,
                    open: 100.0,
                    high: 100.0,
                    low: 100.0,
                    close: 100.0,
                    feed: PriceFeed::Iex,
                    ..Default::default()
                }],
            };
            data.update_current_bar(Interval::M15, now.timestamp(), previous);
            data
        };
        let first = update(
            r#"{"latestTrade":{"t":"2026-12-07T15:31:00Z","p":100}}"#,
            None,
        );
        let minute = update(
            r#"{"latestTrade":{"t":"2026-12-07T15:34:30Z"},
                               "minuteBar":{"t":"2026-12-07T15:33:00Z","c":102}}"#,
            Some(&first),
        );
        let stale_trade = update(
            r#"{"latestTrade":{"t":"2026-12-07T15:32:45Z","p":99}}"#,
            Some(&minute),
        );
        for data in [&minute, &stale_trade] {
            assert_eq!((data.quote.price, data.candles[0].close), (102.0, 102.0));
            assert_eq!(data.quote.timing.regular, None);
            assert_eq!(data.quote.timing.regular_bar, Some(start + 180));
            assert!(crate::alerts::quote_sample(&data.quote, now).is_none());
        }
        let new_trade = update(
            r#"{"latestTrade":{"t":"2026-12-07T15:34:00Z","p":103}}"#,
            Some(&stale_trade),
        );
        let same_minute = update(
            r#"{"minuteBar":{"t":"2026-12-07T15:34:00Z","c":101}}"#,
            Some(&new_trade),
        );
        for data in [&new_trade, &same_minute] {
            assert_eq!((data.quote.price, data.candles[0].close), (103.0, 103.0));
            assert_eq!(data.quote.timing.regular, Some(start + 240));
            assert_eq!(data.quote.timing.regular_bar, None);
        }
    }

    #[test]
    fn a_minute_fallback_uses_its_own_session_and_requires_its_own_price() {
        let minute: Snapshot = serde_json::from_str(
            r#"{
            "latestTrade":{"t":"2026-12-07T15:33:00Z"},
            "minuteBar":{"t":"2026-12-07T13:00:00Z","c":102},
            "dailyBar":{"c":100}
        }"#,
        )
        .unwrap();
        let stock = quote_from_snapshot("CRWV", &minute, false).unwrap();
        assert_eq!(
            (stock.price, stock.timing.regular, stock.timing.regular_bar),
            (100.0, None, None)
        );
        let crypto = quote_from_snapshot("BTC-USD", &minute, false).unwrap();
        assert_eq!((crypto.price, crypto.timing.regular), (102.0, None));
        assert_eq!(crypto.timing.regular_bar, Some(1_796_648_400));
        let only_after_hours: Snapshot = serde_json::from_str(
            r#"{
            "minuteBar":{"t":"2026-12-07T22:05:00Z","c":104}
        }"#,
        )
        .unwrap();
        let lean = quote_from_snapshot("CRWV", &only_after_hours, false).unwrap();
        assert_eq!(
            (lean.price, lean.timing.regular, lean.timing.regular_bar),
            (104.0, None, None)
        );
        let no_price: Snapshot = serde_json::from_str(
            r#"{
            "latestTrade":{"t":"2026-12-07T22:00:00Z"},
            "minuteBar":{"t":"2026-12-07T15:33:00Z"},
            "dailyBar":{"c":100}
        }"#,
        )
        .unwrap();
        let daily = quote_from_snapshot("CRWV", &no_price, false).unwrap();
        assert_eq!(daily.price, 100.0);
        assert_eq!(daily.timing.regular_bar, None);
        assert_eq!((daily.timing.regular, daily.timing.extended), (None, None));
    }

    #[test]
    fn empty_snapshot_is_an_error() {
        let snap: Snapshot = serde_json::from_str("{}").unwrap();
        let err = quote_from_snapshot("NOPE", &snap, true).unwrap_err();
        assert!(err.to_string().contains("no data for 'NOPE'"), "{err}");
    }

    #[test]
    fn desc_bars_reverse_to_ascending_candles() {
        let raw = r#"{
          "bars": [
            {"t": "2026-07-10T15:55:00Z", "o": 214.4, "h": 214.6, "l": 214.3, "c": 214.5, "v": 900},
            {"t": "2026-07-10T15:50:00Z", "o": 214.1, "h": 214.5, "l": 214.0, "c": 214.4, "v": 800},
            {"t": "2026-07-10T15:45:00Z", "o": 214.0, "h": 214.2, "l": 213.9, "c": 214.1}
          ],
          "symbol": "AAPL",
          "next_page_token": null
        }"#;
        let parsed: StockBars = serde_json::from_str(raw).unwrap();
        let candles = candles_from_desc(parsed.bars.unwrap());
        assert_eq!(candles.len(), 3);
        assert!(
            candles.windows(2).all(|w| w[0].ts < w[1].ts),
            "not ascending"
        );
        assert_eq!(candles[0].close, 214.1);
        assert_eq!(candles[0].volume, None);
        assert_eq!(candles[2].close, 214.5);
        assert_eq!(candles[2].volume, Some(900.0));
    }

    #[test]
    fn bars_without_close_or_timestamp_are_dropped() {
        let bars = vec![
            AlpacaBar {
                t: "2026-07-10T15:55:00Z".into(),
                c: Some(1.0),
                ..Default::default()
            },
            AlpacaBar {
                t: "2026-07-10T15:50:00Z".into(),
                c: None,
                ..Default::default()
            },
            AlpacaBar {
                t: "not-a-date".into(),
                c: Some(2.0),
                ..Default::default()
            },
        ];
        let candles = candles_from_desc(bars);
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].close, 1.0);
        assert_eq!(candles[0].open, 1.0); // open falls back to close
    }

    #[test]
    fn null_bars_parse_as_empty() {
        let parsed: StockBars =
            serde_json::from_str(r#"{"bars": null, "symbol": "X", "next_page_token": null}"#)
                .unwrap();
        assert!(candles_from_desc(parsed.bars.unwrap_or_default()).is_empty());
    }

    #[test]
    fn crypto_wrappers_are_maps_by_pair() {
        let raw = r#"{
          "snapshots": {
            "BTC/USD": {
              "latestTrade": {"t": "2026-07-10T12:00:00Z", "p": 65000.5, "s": 0.01},
              "prevDailyBar": {"t": "2026-07-09T05:00:00Z", "o": 64000.0, "h": 65500.0, "l": 63800.0, "c": 64500.0, "v": 5000.0}
            }
          }
        }"#;
        let mut parsed: CryptoSnapshots = serde_json::from_str(raw).unwrap();
        let snap = parsed
            .snapshots
            .as_mut()
            .unwrap()
            .remove("BTC/USD")
            .unwrap();
        let q = quote_from_snapshot("BTC-USD", &snap, false).unwrap();
        assert_eq!(q.symbol, "BTC-USD");
        assert_eq!(q.price, 65000.5);
        assert_eq!(q.prev_close, Some(64500.0));

        let raw = r#"{
          "bars": {
            "BTC/USD": [
              {"t": "2026-07-10T12:00:00Z", "o": 64990.0, "h": 65010.0, "l": 64980.0, "c": 65000.0, "v": 12.5},
              {"t": "2026-07-10T11:55:00Z", "o": 64970.0, "h": 64995.0, "l": 64960.0, "c": 64990.0, "v": 10.0}
            ]
          },
          "next_page_token": null
        }"#;
        let mut parsed: CryptoBars = serde_json::from_str(raw).unwrap();
        let candles = candles_from_desc(parsed.bars.as_mut().unwrap().remove("BTC/USD").unwrap());
        assert_eq!(candles.len(), 2);
        assert!(candles[0].ts < candles[1].ts);
    }

    #[test]
    fn error_messages_by_status() {
        let auth = error_message(StatusCode::FORBIDDEN, r#"{"message":"forbidden."}"#);
        assert!(auth.contains("invalid Alpaca key"), "{auth}");
        assert!(auth.contains("alpaca.markets"), "{auth}");

        // Bad keys answer 401 with an nginx HTML page, not JSON.
        let html = error_message(
            StatusCode::UNAUTHORIZED,
            "<html>401 Authorization Required</html>",
        );
        assert!(html.contains("invalid Alpaca key"), "{html}");

        // The subscription error is a 403 on snapshots and a 422 elsewhere;
        // both must surface the API message, not the bad-key hint.
        for status in [StatusCode::FORBIDDEN, StatusCode::UNPROCESSABLE_ENTITY] {
            let sip = error_message(
                status,
                r#"{"code":42210000,"message":"subscription does not permit querying recent SIP data"}"#,
            );
            assert!(sip.starts_with("subscription does not permit"), "{sip}");
            assert!(sip.contains("ALPACA_FEED=iex"), "{sip}");
        }

        let limit = error_message(StatusCode::TOO_MANY_REQUESTS, "");
        assert!(limit.contains("200 req/min"), "{limit}");

        let other = error_message(StatusCode::INTERNAL_SERVER_ERROR, "oops");
        assert!(other.contains("Alpaca API 500"), "{other}");
        assert!(other.contains("oops"), "{other}");
    }

    /// Live end-to-end check against the real API (4 requests: one equity,
    /// one crypto pair, snapshot + bars each).
    /// Run: APCA_API_KEY_ID=… APCA_API_SECRET_KEY=… cargo test live_alpaca -- --ignored
    #[tokio::test]
    #[ignore = "live API call; needs APCA_API_KEY_ID and APCA_API_SECRET_KEY"]
    async fn live_alpaca_smoke() {
        let id = std::env::var("APCA_API_KEY_ID").expect("set APCA_API_KEY_ID");
        let secret = std::env::var("APCA_API_SECRET_KEY").expect("set APCA_API_SECRET_KEY");
        let client = Alpaca::new(id, secret).unwrap();
        for symbol in ["AAPL", "BTC-USD"] {
            let data = client
                .fetch(symbol, Range::D5, Interval::M15, Sessions::Regular)
                .await
                .unwrap();
            assert!(data.quote.price > 0.0, "{symbol}: no price");
            assert!(!data.candles.is_empty(), "{symbol}: no candles");
            assert!(
                data.candles.windows(2).all(|w| w[0].ts <= w[1].ts),
                "{symbol}: candles not ascending"
            );
        }
    }
}
