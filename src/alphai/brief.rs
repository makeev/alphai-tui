//! One watchlist snapshot. Keep the two ranked sections in server order:
//! a filing can stand for a story and Form 4 legs may share a source URL.

use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;

pub const KEY: &str = "~brief";
pub const MAX_TICKERS: usize = 100;

/// This endpoint accepts 20 characters, starting with a letter or digit.
/// A single price-only symbol such as ^GSPC would fail the entire request.
fn valid_ticker(ticker: &str) -> bool {
    ticker.len() <= 20
        && ticker
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && ticker
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
}

pub fn askable(symbols: &[String]) -> Vec<String> {
    let mut tickers = Vec::new();
    for ticker in symbols.iter().filter(|s| valid_ticker(s)) {
        if !tickers.contains(ticker) {
            tickers.push(ticker.clone());
            if tickers.len() == MAX_TICKERS {
                break;
            }
        }
    }
    tickers
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Snapshot {
    pub generated_at: DateTime<Utc>,
    pub hours: u16,
    pub tickers: Vec<String>,
    pub unknown_tickers: Vec<String>,
    pub events: Vec<Event>,
    pub filings: Vec<Event>,
    pub upcoming_earnings: Vec<EarningsDate>,
    #[serde(default)]
    pub events_truncated: bool,
    #[serde(default)]
    pub filings_truncated: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct EarningsDate {
    pub ticker: String,
    pub report_date: NaiveDate,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Event {
    pub uid: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub source_domain: String,
    #[serde(default)]
    pub source_type: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub article_url: String,
    pub time_published: DateTime<Utc>,
    pub matched_tickers: Vec<String>,
    #[serde(default)]
    pub listing_matches: Vec<ListingMatch>,
    #[serde(default)]
    pub signals: Vec<Signal>,
    #[serde(default)]
    pub relevance_score: u8,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ListingMatch {
    pub requested_ticker: String,
    pub matched_ticker: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Signal {
    pub ticker: String,
    pub sentiment: Option<String>,
}

impl Event {
    /// Prefer a direct tag. If the story is about a US listing such as
    /// SAP and only SAP.DE is watched, use the requested listing's chart.
    pub fn ticker<'a>(&self, watchlist: &'a [String]) -> Option<&'a str> {
        watchlist
            .iter()
            .find(|t| {
                // A matched US ticker can also be on the watchlist beyond
                // the 100 requested. In that case there is no direct pair.
                self.matched_tickers.contains(t)
                    && (!self.listing_matches.iter().any(|m| m.matched_ticker == **t)
                        || self
                            .listing_matches
                            .iter()
                            .any(|m| m.requested_ticker == **t))
            })
            .or_else(|| {
                watchlist.iter().find(|t| {
                    self.listing_matches.iter().any(|m| {
                        m.requested_ticker == **t
                            && self.matched_tickers.contains(&m.matched_ticker)
                    })
                })
            })
            .map(String::as_str)
    }

    /// Signals stay with their own listing, including when a story has
    /// matches on several exchanges.
    pub fn sentiment(&self, ticker: &str) -> Option<&str> {
        self.signals
            .iter()
            .find(|s| s.ticker == ticker)?
            .sentiment
            .as_deref()
            .filter(|s| matches!(*s, "positive" | "negative" | "neutral"))
    }

    /// Licensed releases have their own permanent page. Prefer the
    /// supplied link when it is on our site, otherwise build the usual one.
    pub fn alphai_url(&self) -> Option<String> {
        if self.article_url.starts_with("https://alphai.io/news/") && web_url(&self.article_url) {
            return Some(self.article_url.clone());
        }
        if !self
            .uid
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return None;
        }
        super::article_url_for(&self.uid, &self.title, Some(self.time_published))
    }
}

fn web_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '"' | '<' | '>'))
        && reqwest::Url::parse(url).is_ok_and(|u| u.has_host())
}

/// The API may echo a dashed share class instead of a dot or BRKA/BRKB.
/// Only restore that spelling when the response itself confirms the alias.
fn dashed(ticker: &str) -> Option<String> {
    match ticker {
        "BRKA" => Some("BRK-A".into()),
        "BRKB" => Some("BRK-B".into()),
        _ => {
            let (base, class) = ticker.split_once('.')?;
            ((1..=5).contains(&base.len())
                && base.bytes().all(|c| c.is_ascii_uppercase())
                && matches!(class, "A" | "B" | "C"))
            .then(|| format!("{base}-{class}"))
        }
    }
}

impl Snapshot {
    pub(super) fn validate(mut self, asked: &[String]) -> Result<Self> {
        ensure!(self.hours == 24, "brief returned a different time window");
        let mut aliases = Vec::new();
        for local in asked.iter().filter(|t| !self.tickers.contains(t)) {
            let Some(tag) = dashed(local).filter(|tag| self.tickers.contains(tag)) else {
                anyhow::bail!("brief did not cover the requested watchlist");
            };
            if !asked.contains(&tag) {
                aliases.push((tag, local));
            }
        }
        let restore = |tag: &mut String| {
            if let Some((_, local)) = aliases.iter().find(|(canonical, _)| canonical == tag) {
                tag.clone_from(local);
            }
        };
        for ticker in self.tickers.iter_mut().chain(&mut self.unknown_tickers) {
            restore(ticker);
            ensure!(
                asked.contains(ticker),
                "brief returned an unexpected ticker"
            );
        }
        for item in &mut self.upcoming_earnings {
            restore(&mut item.ticker);
            ensure!(
                asked.contains(&item.ticker),
                "unexpected earnings ticker in brief"
            );
        }
        for event in self.events.iter_mut().chain(&mut self.filings) {
            for ticker in &mut event.matched_tickers {
                ensure!(valid_ticker(ticker), "invalid ticker in brief");
                restore(ticker);
            }
            for signal in &mut event.signals {
                restore(&mut signal.ticker);
            }
            ensure!(
                !event.uid.trim().is_empty() && event.ticker(asked).is_some(),
                "unmatched event in brief"
            );
            for value in [
                &mut event.title,
                &mut event.summary,
                &mut event.source_domain,
                &mut event.category,
                &mut event.source_type,
            ] {
                if value.contains(char::is_control) {
                    *value = value.replace(char::is_control, " ");
                }
            }
            if !web_url(&event.url) {
                event.url.clear();
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alphai;
    use crate::poller::SourceEvent;
    use serde_json::json;

    #[test]
    fn supported_symbols_only_once_in_watchlist_order() {
        let mut list = [
            "^GSPC",
            "-BAD",
            ".X",
            "",
            "1.HK",
            "BRK.B",
            "BINANCE:BTCUSDT",
            "BRK.B",
            "A,B",
            "BTC-USD",
            "12345678901234567890",
            "123456789012345678901",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            askable(&list),
            ["1.HK", "BRK.B", "BTC-USD", "12345678901234567890"]
        );
        list.extend((0..150).map(|i| format!("A{i}")));
        let tickers = askable(&list);
        assert_eq!(tickers.len(), 100);
        assert_eq!(tickers.last().unwrap(), "A95");
    }

    #[test]
    fn a_foreign_listing_can_show_the_story_without_borrowing_an_adrs_tone() {
        let mut event: Event = serde_json::from_value(json!({
            "uid": "a", "title": "New product", "time_published": "2026-02-01T10:00:00Z",
            "matched_tickers": ["SAP"], "signals": [{"ticker": "SAP", "sentiment": "positive"}],
            "listing_matches": [{"requested_ticker": "SAP.DE", "matched_ticker": "SAP"}]
        }))
        .unwrap();
        assert_eq!(event.ticker(&["SAP.DE".into()]), Some("SAP.DE"));
        assert_eq!(
            event.ticker(&["SAP.DE".into(), "SAP".into()]),
            Some("SAP.DE")
        );
        event.listing_matches.push(ListingMatch {
            requested_ticker: "SAP".into(),
            matched_ticker: "SAP".into(),
        });
        assert_eq!(event.ticker(&["SAP.DE".into(), "SAP".into()]), Some("SAP"));
        assert_eq!(event.ticker(&["ASML".into()]), None);
        assert_eq!(event.sentiment("SAP.DE"), None);
        assert_eq!(event.sentiment("SAP"), Some("positive"));
    }

    #[test]
    fn a_missing_symbol_or_a_different_window_is_not_an_empty_brief() {
        let mut reply = Snapshot {
            tickers: vec!["AMD".into()],
            hours: 24,
            ..Default::default()
        };
        assert!(
            reply
                .clone()
                .validate(&["AMD".into(), "NVDA".into()])
                .is_err()
        );
        assert!(reply.clone().validate(&["AMD".into()]).is_ok());
        reply.hours = 4;
        assert!(reply.validate(&["AMD".into()]).is_err());
    }

    #[tokio::test]
    async fn failures_identify_the_list_that_requested_the_brief() {
        let asked = vec!["AMD".to_string()];
        let (commands, rx) = tokio::sync::mpsc::unbounded_channel();
        let (tx, mut outputs) = tokio::sync::mpsc::unbounded_channel();
        commands
            .send(alphai::Cmd::FetchBrief(asked.clone()))
            .unwrap();
        drop(commands);
        alphai::run(None, rx, tx).await;
        let Some(SourceEvent::Alphai(alphai::Event::Brief { tickers, result })) =
            outputs.recv().await
        else {
            panic!("expected a brief response");
        };
        assert_eq!(tickers, asked);
        assert!(result.unwrap_err().contains("API key"));
        assert!(outputs.recv().await.is_none());
    }

    #[tokio::test]
    async fn one_request_includes_only_tickers_and_section_limits() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = alphai::Client {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            base: format!("http://{}", listener.local_addr().unwrap()),
            key: "test".into(),
        };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(&mut socket).lines();
            let request = lines.next_line().await.unwrap().unwrap();
            let mut headers = Vec::new();
            while let Some(header) = lines.next_line().await.unwrap().filter(|h| !h.is_empty()) {
                headers.push(header.to_ascii_lowercase());
            }
            assert!(headers.contains(&"authorization: bearer test".into()));
            let body = json!({
                "hours":24, "generated_at":"2026-02-01T14:00:00Z",
                "tickers":["BRK-B","UNKNOWN"], "unknown_tickers":["UNKNOWN"],
                "events_truncated":true,
                "events":[{
                    "uid":"a", "title":"New\nproduct", "time_published":"2026-02-01T10:00:00Z",
                    "article_url": "https://alphai.io/news/prnewswire/abc",
                    "url":"file:///bad", "matched_tickers":["BRK-B"],
                    "signals":[{"ticker":"BRK-B","sentiment":"neutral"}]
                }],
                "filings":[], "upcoming_earnings":[{"report_date":"2026-02-04","ticker":"BRK-B"}],
            })
            .to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes()).await.unwrap();
            request
        });

        let asked = ["UNKNOWN".into(), "BRK.B".into()];
        let snapshot = client.brief(&asked).await.unwrap();
        assert_eq!(
            server.await.unwrap(),
            "GET /api/news/brief/?tickers=UNKNOWN%2CBRK.B&hours=24&limit=20 HTTP/1.1"
        );
        assert_eq!(snapshot.unknown_tickers, ["UNKNOWN"]);
        assert!(snapshot.events_truncated && !snapshot.filings_truncated);
        assert_eq!(snapshot.upcoming_earnings[0].ticker, "BRK.B");
        let story = &snapshot.events[0];
        assert_eq!(story.title, "New product");
        assert_eq!(story.ticker(&asked), Some("BRK.B"));
        assert_eq!(story.sentiment("BRK.B"), Some("neutral"));
        assert!(story.url.is_empty());
        assert_eq!(
            story.alphai_url().as_deref(),
            Some("https://alphai.io/news/prnewswire/abc")
        );
    }
}
