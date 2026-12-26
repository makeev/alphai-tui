//! Radar wire contract: how much news each ticker has in the window against
//! its own usual pace, the tone of it, and the stories behind it.
//!
//! One request answers a whole watchlist, which is what lets the main
//! screen carry a line of news per ticker without a request per ticker.
//! The reading describes coverage. It is not a trading signal, and nothing
//! here may present it as one: `elevated` is the API's own word for a
//! ticker with far more stories than it usually gets.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer};

/// The activity score from which a ticker's coverage counts as elevated,
/// the same line alphai.io/radar draws.
pub const ELEVATED: f64 = 3.0;
/// Past this tone the news leans one way, on the scale of -1 to 1; the API
/// draws its positive and negative filters at the same place.
pub const TONE_LEAN: f64 = 0.15;
/// The most tickers one watchlist request asks for: the API's page limit.
pub const MAX_TICKERS: usize = 100;
/// Rows of the market list. One page, never followed by a second: the
/// loudest names are the point, and the page is 90 KB already.
pub const MARKET_ROWS: usize = 50;

/// Whose news the reading ranks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadarScope {
    /// Every ticker the API covers, loudest first. The default: the main
    /// screen already shows the watchlist's own readings.
    #[default]
    Market,
    /// The tickers on the local watchlist.
    Watchlist,
}

impl RadarScope {
    pub const ALL: [Self; 2] = [Self::Market, Self::Watchlist];

    pub fn next(self) -> Self {
        match self {
            Self::Market => Self::Watchlist,
            Self::Watchlist => Self::Market,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Market => "market",
            Self::Watchlist => "watchlist",
        }
    }
}

/// How far back the reading counts stories.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadarWindow {
    #[default]
    H24,
    H4,
}

impl RadarWindow {
    pub const ALL: [Self; 2] = [Self::H24, Self::H4];

    pub fn next(self) -> Self {
        match self {
            Self::H24 => Self::H4,
            Self::H4 => Self::H24,
        }
    }

    /// The wire value and the label.
    pub fn name(self) -> &'static str {
        match self {
            Self::H24 => "24h",
            Self::H4 => "4h",
        }
    }
}

/// Cache key of a reading: what the app tracks inflight and errors under.
pub fn radar_key(scope: RadarScope, window: RadarWindow) -> String {
    format!("radar:{}:{}", scope.name(), window.name())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadarRequest {
    pub scope: RadarScope,
    pub window: RadarWindow,
    /// The local watchlist for `RadarScope::Watchlist`, empty for the market.
    pub tickers: Vec<String>,
}

impl RadarRequest {
    pub fn key(&self) -> String {
        radar_key(self.scope, self.window)
    }
}

/// The tickers of `symbols` the API can be asked about: its own spelling,
/// once each, no more than a page. A provider's own form
/// (`BINANCE:BTCUSDT`) has prices but no news and would only cost the
/// request.
pub fn askable(symbols: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for symbol in symbols {
        if super::earnings_calendar::valid_ticker(symbol) && !out.contains(symbol) {
            out.push(symbol.clone());
        }
        if out.len() == MAX_TICKERS {
            break;
        }
    }
    out
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Snapshot {
    /// The moment the reading ends at, which on a delayed plan is well
    /// before now.
    #[serde(default)]
    pub as_of: Option<DateTime<Utc>>,
    #[serde(default)]
    pub access: Access,
    #[serde(default)]
    pub summary: Summary,
    #[serde(default)]
    pub event_context: ContextStatus,
    #[serde(default)]
    pub results: Vec<Reading>,
}

impl Snapshot {
    pub fn reading(&self, ticker: &str) -> Option<&Reading> {
        self.results.iter().find(|r| r.ticker == ticker)
    }

    /// Puts share classes back into the spelling the reader uses. The API
    /// takes `BRK.B` for `BRK-B` and answers with its own form, which would
    /// leave the watched one looking like it had no news.
    pub fn spell_as(&mut self, own: &[String]) {
        for r in &mut self.results {
            if own.contains(&r.ticker) {
                continue;
            }
            if let Some(symbol) = own.iter().find(|s| {
                s.rsplit_once('.').is_some_and(|(base, class)| {
                    class.len() == 1 && r.ticker == format!("{base}-{class}")
                })
            }) {
                r.ticker = symbol.clone();
            }
        }
    }
}

/// What the plan behind the key gets.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Access {
    #[serde(default)]
    pub delay_seconds: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Summary {
    #[serde(default)]
    pub active_tickers: u64,
    #[serde(default)]
    pub elevated_tickers: u64,
}

/// Whether the SEC and insider side of the reading could be read at all:
/// without it a zero means "unknown", not "none".
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ContextStatus {
    #[serde(default)]
    pub status: String,
}

impl ContextStatus {
    pub fn available(&self) -> bool {
        self.status == "available"
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Reading {
    pub ticker: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Every story in the window, broad market pieces included.
    #[serde(default)]
    pub stories: u64,
    #[serde(default)]
    pub outlets: u64,
    /// The stories the comparison counts: about this ticker, not a list of
    /// thirty.
    #[serde(default)]
    pub model_stories: u64,
    /// How many of those it usually gets in a window this long. None while
    /// it has too little history to say.
    #[serde(default)]
    pub stories_expected: Option<f64>,
    /// How unusual the count is; 0 is its usual pace or less.
    #[serde(default)]
    pub news_z: Option<f64>,
    #[serde(default)]
    pub sent: Tone,
    /// Change of the tone against the window before.
    #[serde(default)]
    pub sent_delta: Option<f64>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default, deserialize_with = "nullable")]
    pub event_context: Context,
}

impl Reading {
    pub fn elevated(&self) -> bool {
        self.news_z.is_some_and(|z| z >= ELEVATED)
    }

    /// The story that stands for the reading.
    pub fn lead(&self) -> Option<&Evidence> {
        self.evidence.first()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Tone {
    /// -1 (all negative) to 1 (all positive); None with too few stories.
    #[serde(default)]
    pub value: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Evidence {
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub source_domain: String,
    #[serde(default)]
    pub time_published: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Context {
    /// Why the counts are missing: `non_sec_symbol` for a coin or a foreign
    /// listing, anything else means the API could not tell.
    #[serde(default)]
    pub reason: Option<String>,
    /// None where it is not known: no SEC filer behind the ticker, or the
    /// context missing from this reading.
    #[serde(default)]
    pub filings_count: Option<u64>,
    #[serde(default)]
    pub filings: Vec<Filing>,
    #[serde(default)]
    pub cluster_buys_count: Option<u64>,
    #[serde(default)]
    pub cluster_buys: Vec<Cluster>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Filing {
    #[serde(default)]
    pub form: String,
    #[serde(default)]
    pub filed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub news_title: Option<String>,
    /// The filing at the SEC.
    #[serde(default)]
    pub sec_url: Option<String>,
}

/// Several insiders of one company buying on the open market within days.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Cluster {
    #[serde(default)]
    pub buyers: u64,
    #[serde(default)]
    pub known_at: Option<DateTime<Utc>>,
}

/// A field the API sends as null when it has nothing to say.
fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = include_str!("../../tests/fixtures/radar.json");

    #[test]
    fn a_live_reading_parses_with_its_gaps_kept_as_gaps() {
        let s: Snapshot = serde_json::from_str(BODY).unwrap();
        assert_eq!(s.access.delay_seconds, 3600);
        assert!(s.as_of.is_some());
        assert!(s.event_context.available());
        let tsla = s.reading("TSLA").unwrap();
        assert!(tsla.elevated());
        assert_eq!((tsla.model_stories, tsla.outlets), (15, 11));
        assert!(!tsla.lead().unwrap().title.is_empty());
        // At its usual pace is a zero score, too short a history is none.
        assert_eq!(s.reading("NVDA").unwrap().news_z, Some(0.0));
        let thin = s.reading("NEWCO").unwrap();
        assert_eq!((thin.news_z, thin.stories_expected), (None, None));
        // One story is too few for a tone.
        assert_eq!(s.reading("AMZN").unwrap().sent.value, None);
        // Crypto has no SEC side: unknown, not zero filings.
        let btc = s.reading("BTC-USD").unwrap();
        assert_eq!(btc.event_context.filings_count, None);
        assert_eq!(
            s.reading("AAPL").unwrap().event_context.filings_count,
            Some(0)
        );
        assert!(s.reading("MSFT").is_none());
    }

    #[test]
    fn missing_and_null_fields_do_not_fail_the_page() {
        let s: Snapshot = serde_json::from_str(
            r#"{"results":[{"ticker":"X","event_context":null,"name":null}],"as_of":null}"#,
        )
        .unwrap();
        assert_eq!(s.results[0].event_context.filings_count, None);
        assert_eq!(s.access.delay_seconds, 0);
        assert!(!s.event_context.available());
    }

    #[test]
    fn only_tickers_the_api_knows_how_to_spell_are_asked_for() {
        let list: Vec<String> = [
            "NVDA",
            "BINANCE:BTCUSDT",
            "BRK-B",
            "NVDA",
            "^GSPC",
            "BTC-USD",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(askable(&list), ["NVDA", "BRK-B", "BTC-USD"]);
        let many: Vec<String> = (0..150).map(|i| format!("T{i}")).collect();
        assert_eq!(askable(&many).len(), MAX_TICKERS);
    }
}
