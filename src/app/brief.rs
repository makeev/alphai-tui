//! A visit to the brief asks once. A slow reader can leave it on
//! screen all day without spending another request, even after the TTL.

use std::time::Instant;

use super::{App, web_page};
use crate::alphai::{
    self,
    brief::{self, EarningsDate, Event, Snapshot},
};
use crate::ui::ViewId;

#[derive(Default)]
pub(crate) struct Brief {
    pub open: bool,
    /// Resolve Auto on the first frame of a visit, when the body size is known.
    pub(super) auto_pending: bool,
    /// Tabbing through Summary should not spend a request.
    pub(super) defer_until: Option<Instant>,
    /// Follow the event into another view only after an explicit choice.
    pub(super) chosen: bool,
    pub data: Option<Box<Snapshot>>,
    pub selected: usize,
    // A shared story can be read from any of its matching price cards.
    card: Option<usize>,
    pub list_top: usize,
    pub scroll: u16,
    // The local spellings we asked about. The server may merge share classes.
    asked: Vec<String>,
    fetched: Option<Instant>,
    requested: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Item<'a> {
    Story(&'a Event),
    Filing(&'a Event),
    Earnings(&'a EarningsDate),
}

impl<'a> Item<'a> {
    pub fn event(self) -> Option<&'a Event> {
        match self {
            Self::Story(e) | Self::Filing(e) => Some(e),
            Self::Earnings(_) => None,
        }
    }

    pub fn ticker(self, watchlist: &'a [String]) -> Option<&'a str> {
        match self {
            Self::Earnings(e) => watchlist
                .iter()
                .find(|t| **t == e.ticker)
                .map(String::as_str),
            Self::Story(e) | Self::Filing(e) => e.ticker(watchlist),
        }
    }

    fn matches_card(self, watchlist: &'a [String], idx: usize) -> bool {
        watchlist
            .get(idx)
            .is_some_and(|s| self.ticker(std::slice::from_ref(s)).is_some())
    }

    // An article id distinguishes individual transactions in the same filing.
    fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Earnings(a), Self::Earnings(b)) => {
                a.ticker == b.ticker && a.report_date == b.report_date
            }
            (Self::Story(a), Self::Story(b)) | (Self::Filing(a), Self::Filing(b)) => {
                !a.uid.is_empty() && a.uid == b.uid
            }
            _ => false,
        }
    }
}

pub(crate) fn items(data: &Snapshot) -> impl Iterator<Item = Item<'_>> {
    data.events
        .iter()
        .map(Item::Story)
        .chain(data.filings.iter().map(Item::Filing))
        .chain(data.upcoming_earnings.iter().map(Item::Earnings))
}

impl Brief {
    pub fn asked_count(&self) -> usize {
        self.asked.len()
    }

    pub fn item(&self) -> Option<Item<'_>> {
        items(self.data.as_deref()?).nth(self.selected)
    }

    pub fn select(&mut self, row: usize) {
        if self
            .data
            .as_deref()
            .and_then(|s| items(s).nth(row))
            .is_none()
        {
            return;
        }
        self.chosen = true;
        if row != self.selected {
            self.selected = row;
            self.card = None;
            self.scroll = 0;
        }
    }

    pub fn step(&mut self, dir: isize) {
        self.select(self.selected.saturating_add_signed(dir));
    }

    pub fn section(&mut self, forward: bool) {
        let Some(s) = &self.data else { return };
        let news = s.events.len();
        let filings = s.filings.len();
        let starts = [
            (0, news),
            (news, filings),
            (news + filings, s.upcoming_earnings.len()),
        ];
        let sections: Vec<_> = starts
            .into_iter()
            .filter(|(_, n)| *n > 0)
            .map(|(i, _)| i)
            .collect();
        if sections.is_empty() {
            return;
        }
        let current = sections.partition_point(|&i| i <= self.selected) - 1;
        let step = if forward { 1 } else { sections.len() - 1 };
        self.select(sections[(current + step) % sections.len()]);
    }
}

impl App {
    pub(crate) fn in_brief(&self) -> bool {
        self.view_id() == ViewId::Summary && self.brief.open
    }

    pub(super) fn toggle_brief(&mut self) {
        self.brief.auto_pending = false;
        self.brief.chosen = false;
        self.brief.open = !self.brief.open;
        if !self.brief.open {
            self.brief.defer_until = None;
        }
        self.brief.requested = self.brief.open;
    }

    /// Resizing a window never opts into a request or reopens a closed panel.
    pub(crate) fn resolve_summary_start(&mut self, fits: bool) {
        if std::mem::take(&mut self.brief.auto_pending)
            && fits
            && self.alphai_enabled
            && (self.brief.data.is_some() || !self.alphai_errors.contains_key(brief::KEY))
            && self.summary_layout == super::SummaryLayout::Cards
            && !brief::askable(&self.symbols).is_empty()
        {
            self.toggle_brief();
        }
    }

    /// The cards track the event, leaving the underlying watchlist cursor
    /// alone so closing the brief restores the previous selection.
    pub(crate) fn brief_cursor(&self) -> Option<usize> {
        self.brief
            .card
            .or_else(|| self.watchlist_index(self.brief.item()?.ticker(&self.symbols)?))
    }

    pub(crate) fn brief_ticker(&self) -> Option<&str> {
        self.symbols.get(self.brief_cursor()?).map(String::as_str)
    }

    pub(super) fn choose_brief_card(&mut self, idx: usize) {
        let Some(symbol) = self.symbols.get(idx) else {
            return;
        };
        let Some(data) = self.brief.data.as_deref() else {
            self.select_symbol(idx);
            return;
        };
        // A shared story can be read against another listing without
        // losing the reader's place to an earlier story about that ticker.
        let matches = |item: Item<'_>| item.matches_card(&self.symbols, idx);
        if self.brief.item().is_some_and(matches) {
            self.brief.chosen = true;
            self.brief.card = Some(idx);
            return;
        }
        let row = items(data).position(matches);
        if let Some(row) = row {
            self.brief.select(row);
            self.brief.card = Some(idx);
        } else {
            self.notice = Some((
                format!("No entry for {symbol} in this brief"),
                Instant::now(),
            ));
        }
    }

    /// Adding a price-only symbol or the 101st ticker changes nothing on
    /// the wire. For a different list wait for r or another explicit visit.
    pub(super) fn brief_watchlist_changed(&mut self) {
        self.brief.card = None;
        if self.brief.asked != brief::askable(&self.symbols) {
            self.brief = Brief {
                open: self.brief.open,
                ..Default::default()
            };
            self.alphai_errors.remove(brief::KEY);
        }
    }

    pub(crate) fn brief_needs_refresh(&self) -> bool {
        !self.brief.requested && self.brief.asked.is_empty()
    }

    pub(super) fn refresh_brief(&mut self) {
        self.brief.defer_until = None;
        // After a watchlist edit the outstanding request is for the old
        // list. Remember the refresh until that response has been discarded.
        if !self.inflight.contains(brief::KEY) || self.brief.asked.is_empty() {
            self.alphai_errors.remove(brief::KEY);
            self.brief.fetched = None;
            self.brief.requested = true;
        }
    }

    pub(super) fn ensure_brief(&mut self, clock: Instant) {
        if !self.in_brief()
            || !self.brief.requested
            || self.inflight.contains(brief::KEY)
            || self.brief.defer_until.is_some_and(|at| clock < at)
        {
            return;
        }
        self.brief.defer_until = None;
        self.brief.requested = false;
        if self.alphai_errors.contains_key(brief::KEY)
            || self
                .brief
                .fetched
                .is_some_and(|t| clock.saturating_duration_since(t) < self.alphai_ttl)
        {
            return;
        }
        let tickers = brief::askable(&self.symbols);
        if !tickers.is_empty() {
            self.brief.asked.clone_from(&tickers);
            if self
                .alphai_tx
                .send(alphai::Cmd::FetchBrief(tickers))
                .is_ok()
            {
                self.inflight.insert(brief::KEY.into());
            } else {
                self.alphai_errors
                    .insert(brief::KEY.into(), "AlphAI is unavailable".into());
            }
        }
    }

    pub(super) fn apply_brief(
        &mut self,
        tickers: Vec<String>,
        result: Result<Box<Snapshot>, String>,
    ) {
        self.inflight.remove(brief::KEY);
        if tickers != brief::askable(&self.symbols) {
            return;
        }
        self.brief.requested = false;
        self.brief.asked = tickers;
        match result {
            Ok(data) => {
                self.alphai_errors.remove(brief::KEY);
                let same = self.brief.item().and_then(|current| {
                    items(&data).enumerate().find(|(_, row)| row.same(current))
                });
                if let Some((index, row)) = same {
                    self.brief.selected = index;
                    self.brief.card = self
                        .brief
                        .card
                        .filter(|&idx| row.matches_card(&self.symbols, idx));
                } else {
                    if self.brief.data.is_some() {
                        self.brief.chosen = false;
                    }
                    self.brief.selected = 0;
                    self.brief.card = None;
                    self.brief.list_top = 0;
                    self.brief.scroll = 0;
                }
                self.brief.data = Some(data);
                self.brief.fetched = Some(Instant::now());
            }
            Err(error) => {
                self.alphai_errors.insert(brief::KEY.into(), error);
            }
        }
    }

    pub(crate) fn brief_url(&self) -> Option<String> {
        let item = self.brief.item()?;
        let event = item.event()?;
        let original = web_page(&event.url);
        let article = event.alphai_url().as_deref().and_then(web_page);
        if matches!(item, Item::Filing(_)) || self.config.news_open_original() {
            original.or(article)
        } else {
            article.or(original)
        }
    }
}
