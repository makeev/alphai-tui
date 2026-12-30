// Everything about the news that does not draw: the request, the reply, the
// cache rules, the link and the question. No Herdr imports, so it runs in tests.

export const VERSION = "0.1.0";
export const SITE = "https://alphai.io/";
const API = "https://api.alphai.io/api/news/brief/";

export const HOURS = 24;
export const LIMIT = 20; // the most the endpoint returns per section
export const MAX_TICKERS = 20;
export const DEFAULT_TICKERS = ["NVDA", "TSLA", "MU", "AAPL", "MSFT"];

const MINUTE = 60_000;
export const FRESH_MS = 30 * MINUTE; // at most 48 requests a day without a click
export const RETRY_MS = 5 * MINUTE; // after a failed one
export const REFRESH_GAP_MS = MINUTE; // between two clicks on Refresh
const DAY = 24 * 60 * MINUTE;

const TICKER = /^[A-Z0-9][A-Z0-9.\-]{0,14}$/;
const KEY = /^ak_[a-z]+_[A-Za-z0-9_\-]{12,200}$/;

export const isKey = (text) => KEY.test(text);
const isTicker = (value) => typeof value === "string" && TICKER.test(value);

/** "nvda, $amd  brk.b" to ["NVDA", "AMD", "BRK.B"]; `bad` is what did not parse. */
export function parseTickers(text) {
  const good = [];
  const bad = [];
  for (const raw of String(text).split(/[\s,;]+/).filter(Boolean)) {
    const ticker = raw.replace(/^\$/, "").toUpperCase();
    if (!TICKER.test(ticker)) bad.push(raw.slice(0, 16));
    else if (!good.includes(ticker)) good.push(ticker);
  }
  return { good, bad };
}

/** The AlphAI key from alphai-tui's config.toml: `alphai = "…"` under `[keys]`. */
export function keyFromTuiConfig(toml) {
  let inKeys = false;
  for (const line of String(toml ?? "").split(/\r?\n/)) {
    const section = line.match(/^\s*\[([^\]]+)\]/);
    if (section) { inKeys = section[1].trim() === "keys"; continue; }
    const value = inKeys && line.match(/^\s*alphai\s*=\s*(["'])(.*?)\1/);
    if (value && isKey(value[2].trim())) return value[2].trim();
  }
  return null;
}

export function requestUrl(tickers) {
  return `${API}?tickers=${tickers.map(encodeURIComponent).join(",")}&hours=${HOURS}&limit=${LIMIT}`;
}

const text = (value) => (typeof value === "string" ? value : "");

function pruneEvent(e, filing) {
  const at = Date.parse(e?.time_published);
  if (!e || !text(e.uid) || !text(e.title) || !Number.isFinite(at)) return null;
  const tickers = (Array.isArray(e.matched_tickers) ? e.matched_tickers : []).filter(isTicker);
  if (!tickers.length) return null;
  const signs = {};
  for (const s of Array.isArray(e.signals) ? e.signals : []) {
    if (tickers.includes(s?.ticker) && ["positive", "negative", "neutral"].includes(s.sentiment)) signs[s.ticker] = s.sentiment;
  }
  return {
    uid: e.uid, title: e.title, summary: text(e.summary), link: siteLink(e.article_url), source: text(e.source_domain),
    at, tickers, signs, score: Number.isFinite(e.relevance_score) ? e.relevance_score : null, filing,
    // The endpoint answers under the US ticker when a foreign listing was asked for.
    asked: (Array.isArray(e.listing_matches) ? e.listing_matches : []).map((m) => m?.requested_ticker).filter(isTicker),
  };
}

/** Only the fields the panel shows, checked: the rest of the reply is dropped. */
export function pruneBrief(reply) {
  const rows = [
    ...(Array.isArray(reply?.events) ? reply.events : []).map((e) => pruneEvent(e, false)),
    ...(Array.isArray(reply?.filings) ? reply.filings : []).map((e) => pruneEvent(e, true)),
  ].filter(Boolean);
  return {
    rows,
    unknown: (Array.isArray(reply?.unknown_tickers) ? reply.unknown_tickers : []).filter(isTicker),
    truncated: Boolean(reply?.events_truncated || reply?.filings_truncated),
  };
}

/** Only links to our own site leave the panel. */
export function siteLink(url) {
  return typeof url === "string" && url.startsWith(SITE) && !/[\s"'`<>\\]/.test(url) ? url : null;
}

export function tagged(link, place) {
  const [base] = link.split("#");
  return `${base}${base.includes("?") ? "&" : "?"}utm_source=herdr&utm_medium=mod&utm_campaign=${place}`;
}

/**
 * What goes into the agent's input: our link and the ticker, never the headline.
 * The MCP's address is there for agents without it: they tell the person what is missing.
 */
export function question(row, ticker) {
  if (!row.link || !TICKER.test(ticker)) return null;
  return `Read ${row.link} and tell me what it means for ${ticker}. Use the AlphAI MCP (alphai.io/mcp) if you have it.`;
}

/** Most important first, newest first among equals. */
const byWeight = (a, b) => (b.score ?? 0) - (a.score ?? 0) || b.at - a.at;

/** The rows to show for "All" (ticker null) or one ticker, from what has been fetched. */
export function rowsFor(briefs, tickers, ticker, now) {
  const seen = new Set();
  const wanted = ticker ? [ticker] : tickers;
  return [briefs.all, ticker && briefs[ticker]].filter(Boolean).flatMap((b) => b.rows)
    .filter((r) => now - r.at < HOURS * 60 * MINUTE + FRESH_MS)
    .filter((r) => wanted.some((t) => r.tickers.includes(t) || r.asked.includes(t)))
    .filter((r) => !seen.has(r.uid) && seen.add(r.uid))
    .sort(byWeight);
}

/** Does the cached reply for `scope` still answer for these tickers? */
export function isFresh(brief, asked, now) {
  return Boolean(brief) && now - brief.at < FRESH_MS && now >= brief.at && asked.every((t) => brief.asked.includes(t));
}

/** One ticker needs its own request only when the shared reply was cut short. */
export function needsOwn(briefs, ticker, now) {
  return Boolean(briefs.all?.truncated) && !isFresh(briefs[ticker], [ticker], now);
}

export function dropOld(briefs, now) {
  return Object.fromEntries(Object.entries(briefs ?? {}).filter(([, b]) => b && now - b.at < DAY && Array.isArray(b.rows)));
}

/** Reads stored JSON. Every redraw reads the same reply several times, so it is parsed once per change. */
export function reader(getItem) {
  const seen = new Map();
  return (name, fallback) => {
    const raw = getItem(name) ?? null;
    if (!seen.has(name) || seen.get(name).raw !== raw) {
      let value = null;
      try { value = JSON.parse(raw); } catch { /* a damaged value counts as none */ }
      seen.set(name, { raw, value });
    }
    return seen.get(name).value ?? fallback;
  };
}

const nextMidnightUtc = (now) => Math.floor(now / DAY) * DAY + DAY;

/** What a refused request means: `key` asks for another key, `until` pauses every request. */
export function refusal(status, body, now) {
  if (status === 401 || status === 403) return { key: true, message: "AlphAI did not accept this key." };
  if (status === 429) {
    const wait = Number(body?.extra?.retry_after_seconds);
    // Up to a minute is the per-minute cap. Longer is the daily one, which ends at 00:00 UTC.
    if (wait > 0 && wait <= 60) return { until: now + wait * 1000, message: "Too many requests in a minute." };
    const limit = Number(body?.extra?.limit_per_day);
    return { until: nextMidnightUtc(now), message: limit > 0 ? `Today's ${limit} requests are used up.` : "Today's requests are used up." };
  }
  return { until: now + RETRY_MS, message: status ? `AlphAI answered with an error (${status}).` : "Could not reach AlphAI." };
}

export function age(at, now) {
  const minutes = Math.max(0, Math.floor((now - at) / MINUTE));
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return hours < 48 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

export function clock(at) {
  const d = new Date(at);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}
