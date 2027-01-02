//! AlphAI feed state and every request-budget guard, in one place.
//!
//! The free tier allows 20 requests/min and 100/day, so fetching is
//! demand-driven: only the feed behind the visible view, only when missing
//! or older than the TTL (`app.alphai_ttl`, default `alphai::CACHE_TTL`,
//! `[ui] alphai_ttl_secs` overrides), never while a fetch for the same key
//! is in flight, never on top of an error (`r` retries), and paging costs
//! at most one request per explicit keypress. Keep every guard here.
//!
//! A TTL tick is a delta poll: it asks what has arrived since the last one
//! and merges that into the top of the bundle, so the loaded pages, the side
//! payload and the row under the reader's cursor all survive. The head fetch
//! that replaces the bundle outright now runs only when the feed is missing,
//! when a filter moved (score or categories), and every `SIDE_REFRESH_FACTOR` TTLs to renew
//! the side payload. Either way it is at most one request per TTL per
//! visible feed, exactly the budget it was before.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::alphai::{self, Article, FeedMode, FeedPayload, InsiderTrades, SentimentSummary, Sort};
use crate::category::Categories;
use crate::insider_decision::InsiderDecision;
use crate::ui;

use super::{App, CalendarSlot, EarningsSlot, NewsScope, RadarSlot, SplitLayout, StripScroll};

/// How many TTLs a polling feed's head page may live for. Merges keep the
/// rows current, so the head fetch is only renewing the side payload and
/// re-anchoring the order; at the default 300s TTL that is every 20 minutes.
/// One request per TTL per visible feed is the budget either way: a tick that
/// refetches the head does not also poll.
const SIDE_REFRESH_FACTOR: u32 = 4;

/// The same under the Split overview, which has a radar reading to pay for
/// and shows none of the side payload the head fetch renews: an hour at the
/// default. The polls between keep the rows current either way.
const OVERVIEW_REFRESH_FACTOR: u32 = 12;

/// How many TTLs a radar reading stays fresh on a plan that gets it an hour
/// late: half an hour at the default. It is an old picture by design there,
/// and the same plan has a hundred requests a day.
const DELAYED_RADAR_FACTOR: u32 = 6;

/// The delay from which the reading counts as an old picture, in seconds.
const LONG_RADAR_DELAY: u64 = 3600;

/// How long the cursor rests on a ticker in the Split overview before its
/// feed is fetched. Walking down a list of eleven would otherwise ask for
/// every feed it passes, two requests each, against twenty a minute.
pub(crate) const FEED_REST: Duration = Duration::from_millis(600);

/// How many TTLs an earnings read stays fresh. A read is published once a
/// quarter and never changes after that, so this is the longest-lived
/// payload here: an hour at the default 300s TTL. Expressed as a factor so
/// the one budget knob a user has (`[ui] alphai_ttl_secs`) still moves it.
/// The evening of a report is covered without a shorter TTL: the filing
/// reaches the news feed within minutes, and `r` refetches on demand.
const EARNINGS_TTL_FACTOR: u32 = 12;

/// How many TTLs the macro calendar stays fresh: six hours at the default.
/// Agency schedules move about once a month, and the window reaches 45 days
/// ahead, so one fetch covers a working day.
const CALENDAR_TTL_FACTOR: u32 = 72;

/// Ticker and market feeds use plain symbols or `*`; the other surfaces
/// have reserved keys. A provider's ticker may itself contain a colon.
fn is_groupable_news(key: &str) -> bool {
    !key.starts_with("ins:")
        && !key.starts_with("ev:")
        && !key.starts_with("earn:")
        && !key.starts_with("radar:")
        && key != alphai::brief::KEY
        && key != alphai::CALENDAR_KEY
        && key != alphai::TRENDING_KEY
}

/// The AlphAI feeds a view can display (`View::feed_shown`). Trending is
/// not a kind: it is a news scope, a different cache key of the news feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    News,
    Insider,
}

/// Cached pageable feed for one cache key: a symbol, `alphai::MARKET_KEY`
/// or `alphai::TRENDING_KEY` for news, `ins:SYM` for insider — the same key
/// `inflight` and `alphai_errors` use.
pub struct FeedBundle {
    pub articles: Vec<Article>,
    /// Side payload of the head fetch (pages never refetch it).
    pub side: Option<FeedPayload>,
    /// Cursor for the next (older) page; None = end of the feed (or gated).
    pub next_cursor: Option<String>,
    /// Position in the arrival stream for the delta poll (`Sort::Ingested`),
    /// None until a poll primes one. Deliberately a separate field from
    /// `next_cursor`: the two cursor families are mutually unreadable and
    /// crossing them is a 400. It rides in the bundle so it dies exactly when
    /// the bundle is replaced (`r`, a moved score filter) and can never
    /// outlive the feed it points into.
    pub delta_cursor: Option<String>,
    /// Last load-more or delta-poll failure, shown under the list without
    /// dropping it.
    pub page_error: Option<String>,
    /// Paging hit the plan's archive horizon: stop offering more pages.
    pub gated: bool,
    /// A delta poll failed over something other than its cursor: stop polling
    /// this bundle until `r`, because nothing here ever retries by itself.
    pub poll_stopped: bool,
    /// Score filter the head fetch carried; None for feeds without one
    /// (trending, insider). A mismatch with the live `news_min_score`
    /// marks the bundle stale.
    pub min_score: Option<u8>,
    /// Category filter the head fetch carried; every category for feeds
    /// that cannot filter on it. Stale on a mismatch, like `min_score`.
    pub categories: Categories,
    /// Sale-label filter an insider head fetch carried; None for the news
    /// feeds. Stale on a mismatch, like `min_score`.
    pub decision: Option<InsiderDecision>,
    /// Rows were dropped locally to follow a filter change before its
    /// refetch landed, so the list is no longer the full answer `decision`
    /// names: stale whatever the filter, until a head fetch replaces it.
    pub partial: bool,
    /// When the head fetch behind this bundle landed: the age of the side
    /// payload, and what the periodic full refresh is measured against.
    pub fetched: Instant,
    /// When the feed last heard from the server at all, head fetch or delta
    /// poll: what the poll cadence is measured against.
    pub polled: Instant,
}

impl FeedBundle {
    pub fn new(
        articles: Vec<Article>,
        side: Option<FeedPayload>,
        next_cursor: Option<String>,
    ) -> Self {
        let now = Instant::now();
        Self {
            articles,
            side,
            next_cursor,
            delta_cursor: None,
            page_error: None,
            gated: false,
            poll_stopped: false,
            min_score: None,
            categories: Categories::default(),
            decision: None,
            partial: false,
            fetched: now,
            polled: now,
        }
    }

    /// Typed side-payload accessors: a view cannot silently read the wrong
    /// rollup off a mismatched bundle, it just renders no rollup.
    pub fn sentiment(&self) -> Option<&SentimentSummary> {
        match &self.side {
            Some(FeedPayload::Sentiment(s)) => Some(s),
            _ => None,
        }
    }

    pub fn insider_trades(&self) -> Option<&InsiderTrades> {
        match &self.side {
            Some(FeedPayload::Insider(t)) => Some(t.as_ref()),
            _ => None,
        }
    }
}

impl App {
    /// Cache key the News view is currently looking at.
    pub fn news_cache_key(&self) -> String {
        match self.news_scope {
            NewsScope::Ticker => self.selected_symbol().to_string(),
            NewsScope::Events => alphai::events_key(self.selected_symbol()),
            NewsScope::Market => alphai::MARKET_KEY.to_string(),
            NewsScope::Trending => alphai::TRENDING_KEY.to_string(),
        }
    }

    /// Whether a fetch for this cache key is in flight (drives the
    /// "loading…" hint under the feed lists).
    pub(crate) fn is_loading(&self, key: &str) -> bool {
        self.inflight.contains(key)
    }

    /// The feed the visible view displays: (cache key, kind). The single
    /// source of truth behind the demand-driven fetch, pagination, refresh
    /// and the article accessors.
    fn active_feed(&self) -> Option<(String, FeedKind)> {
        let kind = ui::VIEWS[self.view_idx].feed_shown()?;
        let key = match kind {
            FeedKind::News => self.news_cache_key(),
            FeedKind::Insider => alphai::insider_key(self.selected_symbol()),
        };
        Some((key, kind))
    }

    /// Head fetch (first page plus side payload) for a feed of `kind`.
    fn head_cmd(&self, kind: FeedKind) -> alphai::Cmd {
        match kind {
            FeedKind::News => match self.news_scope {
                NewsScope::Ticker => alphai::Cmd::FetchNews {
                    symbol: Some(self.selected_symbol().to_string()),
                    cursor: None,
                    min_relevance: Some(self.news_min_score),
                    categories: self.news_categories,
                    collapse: self.collapse_news,
                    sort: Sort::Published,
                },
                NewsScope::Market => alphai::Cmd::FetchNews {
                    symbol: None,
                    cursor: None,
                    min_relevance: Some(self.news_min_score),
                    categories: self.news_categories,
                    collapse: self.collapse_news,
                    sort: Sort::Published,
                },
                NewsScope::Events => alphai::Cmd::FetchEvents {
                    symbol: self.selected_symbol().to_string(),
                    cursor: None,
                },
                NewsScope::Trending => alphai::Cmd::FetchTrending,
            },
            FeedKind::Insider => alphai::Cmd::FetchInsider {
                symbol: self.selected_symbol().to_string(),
                cursor: None,
                min_relevance: Some(self.insider_min_score),
                decision: self.insider_decision,
                side: true,
                sort: Sort::Published,
            },
        }
    }

    /// Next-page fetch continuing an already shown feed.
    fn page_cmd(&self, kind: FeedKind, cursor: String) -> alphai::Cmd {
        match kind {
            FeedKind::News if self.news_scope == NewsScope::Events => alphai::Cmd::FetchEvents {
                symbol: self.selected_symbol().to_string(),
                cursor: Some(cursor),
            },
            FeedKind::News => alphai::Cmd::FetchNews {
                symbol: (self.news_scope == NewsScope::Ticker)
                    .then(|| self.selected_symbol().to_string()),
                cursor: Some(cursor),
                min_relevance: Some(self.news_min_score),
                categories: self.news_categories,
                collapse: self.collapse_news,
                sort: Sort::Published,
            },
            FeedKind::Insider => alphai::Cmd::FetchInsider {
                symbol: self.selected_symbol().to_string(),
                cursor: Some(cursor),
                min_relevance: Some(self.insider_min_score),
                decision: self.insider_decision,
                side: false,
                sort: Sort::Published,
            },
        }
    }

    /// Whether a feed has a delta poll behind it. Trending does not (a
    /// fixed top-10 endpoint with no cursor and no `sort`), nor do events
    /// (the server answers `event_type` with `sort=ingested` with a 400: a
    /// row gets its event after it enters the feed, so a delta position
    /// would already be past it). Both refetch their head on the TTL like
    /// every feed did before.
    fn feed_polls(&self, kind: FeedKind) -> bool {
        !(kind == FeedKind::News
            && matches!(self.news_scope, NewsScope::Trending | NewsScope::Events))
    }

    /// Delta poll of a shown feed: same filters, ingest ordering, and the
    /// bundle's own poll position (None primes a fresh one).
    fn poll_cmd(&self, kind: FeedKind, cursor: Option<String>) -> Option<alphai::Cmd> {
        if !self.feed_polls(kind) {
            return None;
        }
        Some(match kind {
            FeedKind::News => alphai::Cmd::FetchNews {
                symbol: (self.news_scope == NewsScope::Ticker)
                    .then(|| self.selected_symbol().to_string()),
                cursor,
                min_relevance: Some(self.news_min_score),
                categories: self.news_categories,
                collapse: self.collapse_news,
                sort: Sort::Ingested,
            },
            FeedKind::Insider => alphai::Cmd::FetchInsider {
                symbol: self.selected_symbol().to_string(),
                cursor,
                min_relevance: Some(self.insider_min_score),
                decision: self.insider_decision,
                side: false,
                sort: Sort::Ingested,
            },
        })
    }

    /// Articles the cursor walks, if fetched: those of the News/Insider
    /// view, and of the Split strip while the arrows are on it (v and Enter
    /// stay inert there otherwise).
    pub fn visible_articles(&self) -> Option<&[Article]> {
        if !self.walks_articles() {
            return None;
        }
        let (key, _) = self.active_feed()?;
        self.feeds.get(&key).map(|b| b.articles.as_slice())
    }

    /// The News view in the layout that has the chart above the list.
    pub(crate) fn news_beside_chart(&self) -> bool {
        self.view_id() == ui::ViewId::News && self.news_layout == crate::app::NewsLayout::Chart
    }

    /// The article the chart should single out: the one open in the News
    /// card while the chart layout shows the two together, or the one the
    /// arrows are on in Split. None anywhere else, so the Chart view keeps
    /// its plain marks.
    pub(crate) fn chart_focus(&self, symbol: &str) -> Option<String> {
        let beside_chart = self.split_news || self.news_beside_chart();
        if !beside_chart || !self.news_scope.is_ticker() || self.selected_symbol() != symbol {
            return None;
        }
        self.visible_articles()?
            .get(self.news_selected)
            .map(|a| a.original.uid.clone())
            .filter(|uid| !uid.is_empty())
    }

    /// The ticker-scoped rows already in the cache, for the price chart's
    /// news marks: its news and, once the Events scope has loaded them, its
    /// corporate events, which reach months back where a busy ticker's news
    /// page covers a day. Read-only on purpose: the chart never asks for a
    /// feed of its own, it garnishes what the News and Split views have
    /// loaded, so the marks cost no request (and are simply absent until
    /// one of those views has fetched the ticker). A row in both feeds is
    /// yielded twice; one candle keeps one mark, so that is harmless.
    pub(crate) fn ticker_articles<'a>(&'a self, symbol: &str) -> impl Iterator<Item = &'a Article> {
        let rows = |key: &str| {
            self.feeds
                .get(key)
                .map_or(&[][..], |b| b.articles.as_slice())
        };
        rows(symbol).iter().chain(rows(&alphai::events_key(symbol)))
    }

    /// The feed row behind an article uid, from any feed in the cache: the
    /// Earnings view joins a read to its filing's corporate event this way.
    pub(crate) fn find_article_by_uid(&self, uid: &str) -> Option<&Article> {
        if uid.is_empty() {
            return None;
        }
        self.feeds
            .values()
            .flat_map(|b| b.articles.iter())
            .find(|a| a.original.uid == uid)
    }

    /// The cached read for one article uid, from any ticker in the cache.
    /// The card needs it in the market and trending scopes too, where the
    /// selected watchlist symbol has nothing to do with the article on
    /// screen, so this scans the whole cache rather than one slot.
    pub(crate) fn find_earnings_by_uid(&self, uid: &str) -> Option<&alphai::EarningsRead> {
        if uid.is_empty() {
            return None;
        }
        self.earnings
            .values()
            .flat_map(|slot| slot.data.reports.iter())
            .find(|read| read.uid == uid)
    }

    pub(crate) fn apply_alphai(&mut self, event: alphai::Event) {
        if matches!(event, alphai::Event::KeyChanged) {
            self.alphai_key_pending = self.alphai_key_pending.saturating_sub(1);
            return;
        }
        // The fetcher is serial: its SetKey acknowledgement arrives after
        // every old-key response and before any new-key request can start.
        if self.alphai_key_pending > 0 {
            return;
        }
        let feed_key = match &event {
            alphai::Event::Feed { key, .. }
            | alphai::Event::PageError { key, .. }
            | alphai::Event::PollError { key, .. }
            | alphai::Event::PollReprime { key }
            | alphai::Event::Error { key, .. } => Some(key),
            _ => None,
        };
        // Whether this answers a head fetch that skipped the chart bundle on
        // purpose (only the label filter moved): retired with the request,
        // whatever came back.
        let side_skipped = feed_key.is_some_and(|k| self.insider_side_skipped.remove(k));
        if let Some(key) = feed_key
            && self.discarded_news_requests.remove(key)
        {
            // Keep the inflight guard until this old reply retires. Even a
            // late error must not block the newly selected grouping mode.
            self.inflight.remove(key);
            return;
        }
        match event {
            alphai::Event::KeyChanged => unreachable!(),
            alphai::Event::Feed {
                key,
                articles,
                side,
                next_cursor,
                mode,
                min_relevance,
                categories,
                decision,
            } => {
                self.inflight.remove(&key);
                self.alphai_errors.remove(&key);
                let collapse = self.collapse_news && is_groupable_news(&key);
                // Read before the bundle is borrowed: a merge into the feed
                // under the reader's cursor has to move the cursor with it.
                // The Split strip has one only while the arrows are on it.
                let active = self
                    .walks_articles()
                    .then(|| self.active_feed().map(|(k, _)| k))
                    .flatten();
                match self.feeds.get_mut(&key) {
                    // A page extends the shown feed (the side payload and the
                    // recorded score filter stay from the head fetch); a
                    // fresh fetch replaces the bundle.
                    Some(b) if mode == FeedMode::Append => {
                        b.next_cursor = next_cursor;
                        b.page_error = None;
                        // Paged-in rows are older articles the reader asked
                        // for, not news arriving: never mark them unseen.
                        self.feed_seen
                            .entry(key)
                            .or_default()
                            .extend(uids(&articles));
                        append_page(&mut b.articles, articles, collapse);
                    }
                    // A delta page merges arrivals into the top: the loaded
                    // pages, the side payload and the row under the cursor all
                    // survive, and the poll position advances.
                    Some(b) if mode == FeedMode::Merge => {
                        // The priming poll carries no position yet: nothing
                        // has arrived since a feed opened seconds ago, so its
                        // page is only there to park the position. It merges
                        // as baseline, unmarked, and under the window floor
                        // (see `merge_arrivals`). Every later poll marks.
                        let prime = b.delta_cursor.is_none();
                        b.delta_cursor = next_cursor;
                        b.page_error = None;
                        b.polled = Instant::now();
                        let fresh = merge_arrivals(&mut b.articles, articles, prime, collapse);
                        if active.as_deref() == Some(key.as_str()) {
                            self.news_selected += fresh.len();
                        }
                        // Only the baseline writes to `feed_seen`: an arrival
                        // stays outside it and renders marked until hovered.
                        if prime {
                            self.feed_seen.entry(key).or_default().extend(fresh);
                        }
                    }
                    // A delta page whose bundle is gone (dropped by `r` while
                    // the poll was in flight) has nothing to merge into, and
                    // its ingest ordering is not a feed anyone can read: drop
                    // it and let the missing bundle refetch its head.
                    _ if mode == FeedMode::Merge => {}
                    _ => {
                        // A head fetch that skipped the chart bundle (only
                        // the label filter moved) or lost it keeps the one
                        // the feed already holds. Only a skipped bundle keeps
                        // its age, so the regular full refresh renews it on
                        // time; one that failed to load starts a fresh age,
                        // or every frame would find the head due again.
                        // Insider feeds only: a news feed's sentiment rollup
                        // that failed to load stays gone, as it always has.
                        let kept = match (&side, self.feeds.get_mut(&key)) {
                            (None, Some(old)) if key.starts_with("ins:") && old.side.is_some() => {
                                Some((old.side.take(), side_skipped.then_some(old.fetched)))
                            }
                            _ => None,
                        };
                        let mut b = FeedBundle::new(articles, side, next_cursor);
                        if let Some((side, fetched)) = kept {
                            b.side = side;
                            if let Some(fetched) = fetched {
                                b.fetched = fetched;
                            }
                        } else if side_skipped && b.side.is_none() {
                            // Skipped with nothing to inherit (`r` dropped
                            // the bundle meanwhile): the head is due at once,
                            // so the next tick brings it whole, chart
                            // included. Once: that fetch asks for the bundle.
                            let due = self.alphai_ttl * (SIDE_REFRESH_FACTOR + 1);
                            b.fetched = Instant::now().checked_sub(due).unwrap_or(b.fetched);
                        }
                        // The server labels Form 4 sales: remembered for the
                        // session, so a ticker without sales keeps the
                        // labelled view and its filter.
                        if b.articles
                            .iter()
                            .any(|a| a.insider.as_ref().is_some_and(|i| i.decision.is_some()))
                            || b.insider_trades().is_some_and(|t| {
                                t.chart_events.iter().any(|e| e.decision.is_some())
                            })
                        {
                            self.insider_labels_seen = true;
                        }
                        b.min_score = min_relevance;
                        b.categories = categories;
                        b.decision = decision;
                        // A server that does not know the filter answers
                        // with every row: say so and fall back to all,
                        // rather than labelling a mixed list "routine".
                        if let Some(filter) = decision.filter(|f| *f != InsiderDecision::All)
                            && b.articles.iter().any(|a| {
                                a.insider.as_ref().is_some_and(|i| {
                                    i.side.as_deref() == Some("sell")
                                        && !filter.keeps(i.decision.as_deref())
                                })
                            })
                        {
                            self.insider_decision = InsiderDecision::All;
                            b.decision = Some(InsiderDecision::All);
                            self.notice = Some((
                                "this AlphAI server does not filter insider sales by label yet"
                                    .to_string(),
                                Instant::now(),
                            ));
                        }
                        // Unseen markers: the first sight of a feed is a
                        // baseline, and a refetch caused by moving a filter
                        // is the reader slicing differently, so both count
                        // as already seen. A plain TTL or manual
                        // refetch leaves genuinely new uids outside
                        // `feed_seen` and they render marked until hovered.
                        let filter_moved = self.feeds.get(&key).is_some_and(|old| {
                            old.min_score != min_relevance
                                || old.categories != categories
                                || old.decision != decision
                        });
                        let first_sight = !self.feed_seen.contains_key(&key);
                        // The article under the cursor stays under it: a
                        // head refetch that slipped a new story into row 0
                        // must not swap the card someone is reading. Gone
                        // from the new page, the row index stays and the
                        // card starts from its top.
                        let reading = (active.as_deref() == Some(key.as_str()))
                            .then(|| self.feeds.get(&key))
                            .flatten()
                            .and_then(|old| old.articles.get(self.news_selected))
                            .map(|a| a.original.uid.clone())
                            .filter(|uid| !uid.is_empty());
                        if let Some(uid) = reading {
                            match b.articles.iter().position(|a| a.original.uid == uid) {
                                Some(i) => self.news_selected = i,
                                None => self.card_scroll = 0,
                            }
                        }
                        let seen = self.feed_seen.entry(key.clone()).or_default();
                        if first_sight || filter_moved {
                            seen.extend(uids(&b.articles));
                        }
                        self.feeds.insert(key, b);
                    }
                }
            }
            alphai::Event::PageError { key, error, gated } => {
                self.inflight.remove(&key);
                let Some(b) = self.feeds.get_mut(&key) else {
                    return;
                };
                b.page_error = Some(error);
                if gated {
                    b.gated = true;
                    b.next_cursor = None;
                }
            }
            // A background poll failed on its own: the shown feed is fine, so
            // the error goes under the list instead of replacing the view, and
            // polling stops until `r` (nothing here retries by itself).
            alphai::Event::PollError { key, error } => {
                self.inflight.remove(&key);
                if let Some(b) = self.feeds.get_mut(&key) {
                    b.page_error = Some(error);
                    b.poll_stopped = true;
                    b.polled = Instant::now();
                }
            }
            // The poll position was rejected (400) or aged past the plan's
            // archive horizon (403). Drop it silently; the next poll primes a
            // fresh one, and `polled` keeps that a TTL away rather than now.
            alphai::Event::PollReprime { key } => {
                self.inflight.remove(&key);
                if let Some(b) = self.feeds.get_mut(&key) {
                    b.delta_cursor = None;
                    b.polled = Instant::now();
                }
            }
            alphai::Event::Earnings { key, data } => {
                self.inflight.remove(&key);
                self.alphai_errors.remove(&key);
                // Cache under the symbol that was asked for: the payload
                // names the share class the filing was made under, which is
                // not always the one on screen (GOOGL carries GOOG's reads).
                let symbol = key.strip_prefix("earn:").unwrap_or(&key).to_string();
                self.earnings.insert(
                    symbol.clone(),
                    EarningsSlot {
                        data: *data,
                        fetched: Instant::now(),
                    },
                );
                self.earnings_arrived(&symbol);
            }
            alphai::Event::ReportCalendar {
                request,
                result,
                blocked,
            } => {
                let success = result.is_ok();
                let identity = request.clone();
                if self
                    .report_calendar
                    .apply(request, result, blocked, Instant::now())
                    && success
                {
                    self.reports_arrived(&identity);
                }
            }
            alphai::Event::Brief { tickers, result } => self.apply_brief(tickers, result),
            alphai::Event::Radar { request, mut data } => {
                let key = request.key();
                data.spell_as(&self.polled_symbols());
                self.inflight.remove(&key);
                self.alphai_errors.remove(&key);
                self.radar.insert(
                    key,
                    RadarSlot {
                        data: *data,
                        tickers: request.tickers,
                        fetched: Instant::now(),
                        renew: false,
                        cut: self.symbols.len() > alphai::radar::MAX_TICKERS,
                    },
                );
            }
            alphai::Event::Calendar { events, from, to } => {
                self.inflight.remove(alphai::CALENDAR_KEY);
                self.alphai_errors.remove(alphai::CALENDAR_KEY);
                if let (Ok(from), Ok(to)) = (from.parse(), to.parse()) {
                    self.calendar = Some(CalendarSlot {
                        events,
                        fetched: Instant::now(),
                        from,
                        to,
                    });
                }
            }
            alphai::Event::CalendarBlocked { key, error } => {
                self.inflight.remove(&key);
                self.report_calendar.paused = Some(error.clone());
                self.alphai_errors.insert(key, error);
            }
            alphai::Event::Error { key, error } => {
                self.inflight.remove(&key);
                // A server without the label filter answers it with a 400;
                // retrying would only repeat it. Back to all, and say why.
                if key.starts_with("ins:")
                    && self.insider_decision != InsiderDecision::All
                    && error.contains("API 400")
                {
                    self.insider_decision = InsiderDecision::All;
                    self.notice = Some((
                        "this AlphAI server does not filter insider sales by label yet".to_string(),
                        Instant::now(),
                    ));
                    return;
                }
                self.alphai_errors.insert(key, error);
            }
        }
    }

    /// Demand-driven AlphAI fetching: only the data behind the visible view,
    /// only when missing or older than the TTL, never while a fetch for
    /// the same key is in flight, and never on top of an error (manual `r`
    /// clears the error and retries) — the free tier is 100 requests/day.
    pub(crate) fn ensure_alphai_data(&mut self) {
        self.ensure_alphai_data_at(self.now(), Instant::now());
    }

    pub(crate) fn ensure_alphai_data_at(&mut self, now: DateTime<Utc>, clock: Instant) {
        // The overlay gate also keeps a TTL refetch from swapping the article
        // out from under the reader mid-scroll. These preconditions hold for
        // every surface, so they live here and the branches below only carry
        // what is specific to their own payload.
        if !self.alphai_enabled
            || self.alphai_key_pending > 0
            || self.settings.open
            || self.article_overlay.open
            || self.calendar_overlay.is_some()
            || self.help.open
            || self.prompt.open
            || self.category_picker.open
            || self.ticker_search.open
        {
            return;
        }
        // The reading goes first: it is the one request that fills a line
        // for every ticker on screen.
        self.ensure_brief(clock);
        self.ensure_radar(clock);
        if !self.selected_symbol().is_empty() {
            self.ensure_feed_data(clock);
        }
        self.ensure_earnings_data();
        self.ensure_calendar(now, clock);
        self.ensure_reports(now, clock);
    }

    /// The feed behind the visible view: head fetch, delta poll, or nothing.
    fn ensure_feed_data(&mut self, clock: Instant) {
        // The view declares which feed it shows (`View::feed_shown`); the
        // guards below are the single copy for every feed kind.
        let Some((key, kind)) = self.active_feed() else {
            return;
        };
        // The filters a head fetch of this feed would carry right now
        // (trending is the exception: server-curated 8+, no filter; insider
        // rows are all one category).
        let (wanted, wanted_categories) = match kind {
            FeedKind::News if matches!(self.news_scope, NewsScope::Ticker | NewsScope::Market) => {
                (Some(self.news_min_score), self.news_categories)
            }
            FeedKind::News => (None, Categories::default()),
            FeedKind::Insider => (Some(self.insider_min_score), Categories::default()),
        };
        let wanted_decision = (kind == FeedKind::Insider).then_some(self.insider_decision);
        // The people mode reads only the chart bundle the feed already
        // holds: while there is one, nothing is refetched or polled behind
        // it (a filter change there filters locally).
        let people = kind == FeedKind::Insider && self.insider_people;
        let overview = self.split_overview();
        // A long list on a short screen leaves the feed no room, and the
        // cursor walking that list pays for nothing until it rests.
        if overview
            && (self.overview_bare
                || self
                    .ticker_moved
                    .is_some_and(|at| clock.saturating_duration_since(at) < FEED_REST))
        {
            return;
        }
        // Rows fetched under another label filter (a key press, an answer to
        // a filter since moved, a ticker cached under an older filter) leave
        // the list at once, before the refetch is even sent: the list never
        // shows rows its pill excludes. Every row belongs under all.
        if kind == FeedKind::Insider && !people {
            let filter = self.insider_decision;
            if let Some(b) = self.feeds.get_mut(&key)
                && filter != InsiderDecision::All
                && b.decision.is_some_and(|d| d != filter)
            {
                b.articles.retain(|a| {
                    filter.keeps(a.insider.as_ref().and_then(|i| i.decision.as_deref()))
                });
                // If the refetch fails and the filter comes back, these rows
                // must not pass for the list they were cut from.
                b.partial = true;
            }
        }
        if self.inflight.contains(&key) || self.alphai_errors.contains_key(&key) {
            return;
        }
        // A head fetch replaces the whole bundle, dropping loaded pages and
        // the reader's place, so it waits until the reader is back at the top
        // row (missing bundles fetch regardless; the Split strip is at 0
        // whenever the arrows are not on it). A changed filter is the exception: page
        // 1 of the new filter is exactly what the user asked for.
        let at_top = self.news_selected == 0;
        let ttl = self.alphai_ttl;
        let cmd = match self.feeds.get(&key) {
            None => Some(self.head_cmd(kind)),
            // Without a chart bundle there is nothing to list people from:
            // the feed runs as it would, and the head fetch brings one.
            Some(b) if people && b.insider_trades().is_some() => None,
            Some(b) => {
                let decision_moved = b.partial
                    || matches!((b.decision, wanted_decision), (Some(have), Some(want)) if have != want);
                let filter_moved = matches!((b.min_score, wanted), (Some(have), Some(want)) if have != want)
                    || b.categories != wanted_categories
                    || decision_moved;
                // A polling feed keeps its rows current by merging arrivals,
                // so its head fetch is only there to renew the side payload
                // (the sentiment rollup, the Form 4 chart) and to re-anchor
                // the order after merges have prepended into it: once every
                // few TTLs is enough. A feed that cannot poll still refetches
                // its head every TTL, as every feed did before.
                let head_ttl = if self.feed_polls(kind) && overview {
                    ttl * OVERVIEW_REFRESH_FACTOR
                } else if self.feed_polls(kind) {
                    ttl * SIDE_REFRESH_FACTOR
                } else {
                    ttl
                };
                if filter_moved || (at_top && b.fetched.elapsed() > head_ttl) {
                    let mut cmd = self.head_cmd(kind);
                    // The chart bundle is the whole year whatever the label
                    // filter: a filter change refetches the list alone.
                    if decision_moved && let alphai::Cmd::FetchInsider { side, .. } = &mut cmd {
                        *side = false;
                        self.insider_side_skipped.insert(key.clone());
                    }
                    Some(cmd)
                } else if !b.poll_stopped && b.polled.elapsed() > ttl {
                    // Merging keeps the loaded pages and the cursor, so this
                    // one runs wherever the reader is: scrolling down used to
                    // mean no updates at all.
                    self.poll_cmd(kind, b.delta_cursor.clone())
                } else {
                    None
                }
            }
        };
        if let Some(cmd) = cmd {
            self.inflight.insert(key);
            let _ = self.alphai_tx.send(cmd);
        }
    }

    /// Whether the visible view is Split in a layout that has a line of news
    /// for every ticker: the desk or the overview.
    pub(crate) fn split_overview(&self) -> bool {
        self.view_id() == ui::ViewId::Split && self.split_layout != SplitLayout::Chart
    }

    /// When the feed the cursor just landed on may be fetched, while that is
    /// still ahead: the event loop wakes for it.
    pub(super) fn feed_rest_until(&self, now: Instant) -> Option<Instant> {
        if self.in_brief() {
            return self.brief.defer_until.filter(|&at| at > now);
        }
        let at = self.ticker_moved.filter(|_| self.split_overview())? + FEED_REST;
        (at > now).then_some(at)
    }

    /// The radar reading the visible view shows, if it shows one.
    fn radar_shown(&self) -> Option<(alphai::RadarScope, alphai::RadarWindow)> {
        if ui::VIEWS[self.view_idx].shows_radar() {
            Some((self.radar_scope, self.radar_window))
        } else if self.split_overview() {
            Some((alphai::RadarScope::Watchlist, alphai::RadarWindow::H24))
        } else {
            None
        }
    }

    /// The reading behind the Split overview.
    pub(crate) fn watchlist_radar_key() -> String {
        alphai::radar_key(alphai::RadarScope::Watchlist, alphai::RadarWindow::H24)
    }

    fn radar_ttl(&self, slot: &RadarSlot) -> Duration {
        if slot.data.access.delay_seconds >= LONG_RADAR_DELAY {
            self.alphai_ttl * DELAYED_RADAR_FACTOR
        } else {
            self.alphai_ttl
        }
    }

    /// One request for the whole watchlist, or for the top of the market:
    /// when there is no reading, when it is past its TTL, or when a ticker
    /// was added that it was never asked about. Taking one off costs
    /// nothing: its line just leaves.
    fn ensure_radar(&mut self, clock: Instant) {
        let Some((scope, window)) = self.radar_shown() else {
            return;
        };
        let key = alphai::radar_key(scope, window);
        if self.inflight.contains(&key) || self.alphai_errors.contains_key(&key) {
            return;
        }
        let tickers = match scope {
            alphai::RadarScope::Market => Vec::new(),
            alphai::RadarScope::Watchlist => alphai::radar::askable(&self.symbols),
        };
        // Without a ticker to name, the request would ask for the market.
        if scope == alphai::RadarScope::Watchlist && tickers.is_empty() {
            return;
        }
        let due = self.radar.get(&key).is_none_or(|slot| {
            slot.renew
                || clock.saturating_duration_since(slot.fetched) > self.radar_ttl(slot)
                // Not for a list longer than a request: every removal
                // would let another ticker in and ask again.
                || (!slot.cut && tickers.iter().any(|t| !slot.tickers.contains(t)))
        });
        if due {
            self.inflight.insert(key);
            let _ = self
                .alphai_tx
                .send(alphai::Cmd::FetchRadar(alphai::RadarRequest {
                    scope,
                    window,
                    tickers,
                }));
        }
    }

    /// Fetch full history only for the Earnings view. A calendar UID gets one
    /// owner lookup and, after a successful miss, at most one canonical lookup.
    fn ensure_earnings_data(&mut self) {
        use super::report_calendar::TargetPhase;
        if !ui::VIEWS[self.view_idx].shows_earnings() {
            return;
        }
        let symbol = self.earnings_symbol().to_string();
        if symbol.is_empty() {
            return;
        }
        let key = alphai::earnings_key(&symbol);
        if self.inflight.iter().any(|k| k.starts_with("earn:"))
            || self.alphai_errors.contains_key(&key)
        {
            return;
        }
        let mut request_symbol = symbol.clone();
        let stale = if let Some(target) = &mut self.earnings_target {
            if let Some(pointer) = &target.event.report_read {
                if self
                    .earnings
                    .get(&symbol)
                    .is_some_and(|s| s.data.reports.iter().any(|r| r.uid == pointer.uid))
                {
                    target.phase = TargetPhase::Done;
                    false
                } else {
                    match target.phase {
                        TargetPhase::Owner => {
                            target.phase = TargetPhase::OwnerLoading;
                            true
                        }
                        TargetPhase::Fallback => {
                            request_symbol = pointer.ticker.clone();
                            target.phase = TargetPhase::FallbackLoading;
                            true
                        }
                        _ => false,
                    }
                }
            } else {
                self.earnings.get(&symbol).is_none_or(|s| {
                    !s.data.unknown && s.fetched.elapsed() > self.alphai_ttl * EARNINGS_TTL_FACTOR
                })
            }
        } else {
            self.earnings.get(&symbol).is_none_or(|s| {
                !s.data.unknown && s.fetched.elapsed() > self.alphai_ttl * EARNINGS_TTL_FACTOR
            })
        };
        if stale {
            self.inflight.insert(key);
            let _ = self.alphai_tx.send(alphai::Cmd::FetchEarnings {
                symbol: request_symbol,
                cache_symbol: symbol,
            });
        }
    }

    pub(crate) fn calendar_ttl(&self) -> Duration {
        self.alphai_ttl * CALENDAR_TTL_FACTOR
    }

    fn ensure_calendar(&mut self, now: DateTime<Utc>, clock: Instant) {
        let due = self.calendar_refresh_requested
            || self.calendar.as_ref().is_none_or(|slot| {
                clock.saturating_duration_since(slot.fetched) >= self.calendar_ttl()
            });
        if due
            && !self.inflight.contains(alphai::CALENDAR_KEY)
            && !self.alphai_errors.contains_key(alphai::CALENDAR_KEY)
        {
            let today = crate::market::et_time(now).date();
            // API boundaries are UTC midnights. One extra UTC day includes
            // the whole last ET day; the agenda clips the response locally.
            self.inflight.insert(alphai::CALENDAR_KEY.to_string());
            self.calendar_refresh_requested = false;
            let _ = self.alphai_tx.send(alphai::Cmd::FetchCalendar {
                from: (today - chrono::Duration::days(alphai::CALENDAR_LOOKBACK_DAYS)).to_string(),
                to: (today + chrono::Duration::days(alphai::CALENDAR_DAYS + 1)).to_string(),
            });
        }
    }

    pub(crate) fn change_alphai_key(&mut self, key: Option<String>) {
        self.alphai_enabled = key.is_some();
        self.alphai_key_pending += 1;
        let _ = self.alphai_tx.send(alphai::Cmd::SetKey(key));
        self.feeds.clear();
        self.feed_seen.clear();
        self.earnings.clear();
        self.radar.clear();
        let reopen = self.in_brief();
        self.brief = Default::default();
        if reopen {
            self.toggle_brief();
        }
        self.calendar = None;
        self.calendar_refresh_requested = false;
        self.report_calendar = Default::default();
        self.earnings_target = None;
        self.calendar_overlay = None;
        self.alphai_errors.clear();
        self.inflight.clear();
        self.discarded_news_requests.clear();
        self.insider_side_skipped.clear();
    }

    /// Save applies grouping to both news scopes. Discard their pages and
    /// both cursor families together; only the visible feed refetches.
    pub(super) fn set_collapse_news(&mut self, collapse: bool) {
        if self.collapse_news == collapse {
            return;
        }
        self.collapse_news = collapse;
        self.discarded_news_requests.extend(
            self.inflight
                .iter()
                .filter(|key| is_groupable_news(key))
                .cloned(),
        );
        self.feeds.retain(|key, _| !is_groupable_news(key));
        self.feed_seen.retain(|key, _| !is_groupable_news(key));
        self.alphai_errors.retain(|key, _| !is_groupable_news(key));
        if self
            .active_feed()
            .is_some_and(|(key, kind)| kind == FeedKind::News && is_groupable_news(&key))
        {
            self.news_selected = 0;
            self.card_scroll = 0;
        }
    }

    /// j at the last row: ask for the feed's next page (explicitly
    /// user-driven, one request per keypress at most; the shared `inflight`
    /// key also blocks a concurrent TTL refetch of the same feed).
    pub(super) fn request_more_articles(&mut self) {
        // Only a list with the cursor on it pages.
        if !self.walks_articles() {
            return;
        }
        let Some((key, kind)) = self.active_feed() else {
            return;
        };
        // A gated feed carries no cursor (the archive guard cleared it).
        let Some(cursor) = self.feeds.get(&key).and_then(|b| b.next_cursor.clone()) else {
            return;
        };
        if self.inflight.contains(&key) {
            return;
        }
        let cmd = self.page_cmd(kind, cursor);
        self.inflight.insert(key);
        let _ = self.alphai_tx.send(cmd);
    }

    /// +/-: move the visible feed's score filter one step (clamped to 1..=10);
    /// news and insider each keep their own value. No fetch happens here: the
    /// visible bundle's recorded `min_score` stops matching and
    /// `ensure_alphai_data` refetches it, at most one request per press
    /// (the shared inflight key absorbs faster presses).
    pub(super) fn adjust_min_score(&mut self, delta: i8) {
        let Some((_, kind)) = self.active_feed() else {
            return;
        };
        let field = match kind {
            FeedKind::News => &mut self.news_min_score,
            FeedKind::Insider => &mut self.insider_min_score,
        };
        let new = (*field as i8).saturating_add(delta).clamp(1, 10) as u8;
        if new != *field {
            *field = new;
            self.news_selected = 0;
            self.card_scroll = 0;
            self.strip = StripScroll::default();
        }
    }

    /// Enter in the category picker: the draft becomes the filter. Like the
    /// score keys this fetches nothing itself: the visible bundle's recorded
    /// `categories` stop matching and `ensure_alphai_data` refetches page 1,
    /// one request per change however many boxes were ticked.
    pub(super) fn apply_categories(&mut self) {
        let draft = self.category_picker.draft;
        self.category_picker = super::CategoryPicker::default();
        if draft != self.news_categories {
            self.news_categories = draft;
            self.news_selected = 0;
            self.card_scroll = 0;
            self.strip = StripScroll::default();
        }
    }

    /// `r`: immediate price cycle, plus drop the visible AlphAI bundle (and
    /// any error) so it refetches — this is also the retry path after 401/429.
    /// `feed_seen` stays: the refetch marks what is actually new.
    pub(super) fn manual_refresh(&mut self) {
        self.refresh.notify_one();
        if self.in_brief() {
            self.refresh_brief();
            return;
        }
        if let Some((scope, window)) = self.radar_shown() {
            let key = alphai::radar_key(scope, window);
            // The reading stays on screen until the new one lands. In the
            // overview the key is mostly pressed for prices, so there it
            // renews only a reading that failed or is a TTL old.
            let overview = self.split_overview();
            let failed = self.alphai_errors.remove(&key).is_some();
            let ttl = self.alphai_ttl;
            if !self.inflight.contains(&key)
                && let Some(slot) = self.radar.get_mut(&key)
                && (failed || !overview || slot.fetched.elapsed() > ttl)
            {
                slot.renew = true;
            }
            if !overview {
                return;
            }
        }
        // Whichever surface is on screen, and only that one: a view showing
        // both must not spend two requests on one keypress.
        if let Some((key, _)) = self.active_feed() {
            self.feeds.remove(&key);
            self.alphai_errors.remove(&key);
        } else if ui::VIEWS[self.view_idx].shows_earnings() {
            let symbol = self.earnings_symbol().to_string();
            let key = alphai::earnings_key(&symbol);
            if self.inflight.contains(&key) {
                return;
            }
            self.alphai_errors.remove(&key);
            if let Some(target) = &mut self.earnings_target {
                if target.event.status == alphai::ReportStatus::Reported
                    && target.event.report_read.is_none()
                {
                    target.refresh_pending = true;
                    self.report_calendar.refresh(Some(&symbol));
                    return;
                }
                target.phase = super::report_calendar::TargetPhase::Owner;
            }
            if !self
                .earnings
                .get(&symbol)
                .is_some_and(|slot| slot.data.unknown)
            {
                self.earnings.remove(&symbol);
            }
        } else if ui::VIEWS[self.view_idx].shows_calendar() {
            if self.calendar_refresh_requested
                || self.inflight.contains(alphai::CALENDAR_KEY)
                || !self.report_calendar.refresh(None)
            {
                return;
            }
            self.calendar_refresh_requested = true;
            self.alphai_errors.remove(alphai::CALENDAR_KEY);
        }
    }

    /// The row under the cursor counts as read: called on every frame from
    /// `ui::draw`, it retires the row's unseen marker. Where nothing walks the
    /// articles (the Split strip without the arrows) there is no cursor and
    /// no marker is cleared.
    pub(crate) fn mark_selected_seen(&mut self) {
        if !self.walks_articles() {
            return;
        }
        let Some((key, _)) = self.active_feed() else {
            return;
        };
        let Some(uid) = self
            .feeds
            .get(&key)
            .and_then(|b| b.articles.get(self.news_selected))
            .map(|a| a.original.uid.clone())
            .filter(|u| !u.is_empty())
        else {
            return;
        };
        self.feed_seen.entry(key).or_default().insert(uid);
    }

    /// Whether a row is new since the reader last looked at this feed:
    /// fetched after the feed's baseline and not hovered yet. Rows without
    /// a uid cannot be tracked and never mark.
    pub(crate) fn is_unseen(&self, key: &str, a: &Article) -> bool {
        !a.original.uid.is_empty()
            && self
                .feed_seen
                .get(key)
                .is_some_and(|seen| !seen.contains(&a.original.uid))
    }
}

/// Non-empty uids of a batch of articles (rows without one cannot be
/// tracked by the unseen markers).
fn uids(articles: &[Article]) -> impl Iterator<Item = String> + '_ {
    articles
        .iter()
        .map(|a| a.original.uid.clone())
        .filter(|u| !u.is_empty())
}

/// Merge a delta page into the top of a feed and return the uids it actually
/// inserted, in insertion order.
///
/// Rows already shown are dropped: the priming page overlaps the published
/// head almost entirely, and a poll can repeat a row across a page boundary.
/// Rows without a uid are dropped too, unlike in `append_page` — here they
/// cannot be deduped, marked or retired, so every poll would stack another
/// copy of them.
///
/// What is left goes ABOVE everything else, newest publication first. Sorting
/// an arrival to its published position is what hides it today: on the market
/// feed a page of 20 rows covers roughly ten minutes, while the median article
/// reaches the feed about half an hour after it was published, and a Form 4
/// days after its trade. The unseen marker is what explains the order to the
/// reader.
///
/// `prime` is the one page that is not arrivals at all, and it takes a floor:
/// rows published before the oldest row the feed shows are dropped. The two
/// orderings cut their pages at different rows, so the newest 20 by arrival
/// and the newest 20 by publication routinely differ at the bottom edge, and
/// the difference is old news the published page cut off, not something that
/// just happened. Merged, it landed at the very top of the feed: a ticker feed
/// whose 20 rows span two weeks put a twelve-day-old article above an article
/// an hour old, unmarked, because the priming page is the baseline. A row
/// under the floor is not lost, it is just below the window: paging down
/// serves it in its published place. Later polls keep every arrival, floor or
/// not, because those demonstrably arrived while the reader was watching, and
/// that is the whole point of polling by arrival.
fn merge_arrivals(
    articles: &mut Vec<Article>,
    page: Vec<Article>,
    prime: bool,
    collapse: bool,
) -> Vec<String> {
    let mut seen: HashSet<String> = articles
        .iter()
        .map(|a| article_identity(a, collapse).to_string())
        .filter(|uid| !uid.is_empty())
        .collect();
    // The bottom of the window the reader is looking at. A bundle that shows
    // nothing (or nothing with a readable timestamp) has no floor to apply.
    let floor = prime
        .then(|| articles.iter().filter_map(|a| a.published()).min())
        .flatten();
    let mut fresh: Vec<Article> = page
        .into_iter()
        .filter(|a| match (floor, a.published()) {
            // An unreadable timestamp cannot be judged against the floor;
            // keep it, the block sort already pins it to the bottom.
            (Some(floor), Some(published)) => published >= floor,
            _ => true,
        })
        .filter(|a| {
            !a.original.uid.is_empty() && seen.insert(article_identity(a, collapse).to_string())
        })
        .collect();
    // Descending publication, with an unparsable timestamp pinned to the
    // bottom of the block instead of jumping it; equal timestamps keep the
    // server's order.
    fresh.sort_by_key(|a| Reverse(a.published().unwrap_or(DateTime::<Utc>::MIN_UTC)));
    let uids = fresh.iter().map(|a| a.original.uid.clone()).collect();
    articles.splice(0..0, fresh);
    uids
}

/// Extend a feed with the next page, dropping rows already shown (a fresh
/// article can shift the window between requests and repeat on the page
/// boundary). Rows without a uid cannot be matched and are kept.
fn append_page(articles: &mut Vec<Article>, page: Vec<Article>, collapse: bool) {
    let mut seen: HashSet<String> = articles
        .iter()
        .map(|a| article_identity(a, collapse).to_string())
        .filter(|uid| !uid.is_empty())
        .collect();
    articles.extend(page.into_iter().filter(|a| {
        a.original.uid.is_empty() || seen.insert(article_identity(a, collapse).to_string())
    }));
}

/// Grouped feeds may receive a new representative of an already shown
/// story after a root change. Keep one row across pages and delta polls;
/// older API responses without a story identity still deduplicate by uid.
fn article_identity(article: &Article, collapse: bool) -> &str {
    if collapse && let Some(story) = article.story_id.as_deref().filter(|id| !id.is_empty()) {
        return story;
    }
    &article.original.uid
}
