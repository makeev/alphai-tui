// AlphAI: today's news for your tickers, beside your agents. A row opens into a
// short summary; "Ask" puts a question about the story into an agent's input and
// leaves Enter to the person.
import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import {
  agents, appHome, checking, exec, focused, home, nextCommand, panes, readTextFile, run, setShared, shared, theme, window,
  writeTextFile,
} from "herdr";
import {
  DEFAULT_TICKERS, LIMIT, MAX_TICKERS, REFRESH_GAP_MS, SITE, VERSION, age, clock, dropOld, isFresh, isKey,
  keyFromTuiConfig, needsOwn, parseTickers, pruneBrief, question, reader, refusal, requestUrl, rowsFor, tagged,
} from "./brief.js";

const LOGO = "mods/alphai/logo.svg";
const REFRESH = "mods/alphai/refresh.svg";
const TICKERS = "alphai.tickers"; // shared and kept by Herdr: every copy shows one list
const REVISION = "alphai.revision"; // bumped after a fetch or a new key, so every copy redraws
const KEY_PAGE = "https://alphai.io/account/api-keys";
const KEY_DIR = () => `${appHome()}/data/alphai`;
const KEY_FILE = () => `${KEY_DIR()}/key`;

// One request at a time per scope, whichever copy asks. Entries expire: a copy can close mid-request.
const running = new Map();
// Keys the API turned down since the app started: asking again every minute would not help.
const refused = new Set();

const load = reader((name) => localStorage.getItem(name));
const save = (name, value) => localStorage.setItem(name, JSON.stringify(value));

export default class AlphAI extends View {
  init(_props, cx) {
    this.key = undefined; // undefined: not looked for yet, null: none
    this.selected = null; // a ticker, or null for all
    this.open = null; // the uid of the open row
    this.editing = false;
    this.note = null; // { text, bad } under the open row or the header
    this.focusedInput = null;
    this.lastAgent = null;

    this.tickerInput = this.field("Add tickers: AMD, BRK.B", (cx) => this.addTickers(cx));
    this.keyInput = this.field("ak_live_…", (cx) => this.saveKey(cx));
    this.keyInput.set_masked(true);

    if (checking()) return;
    cx.spawn(async (cx) => {
      // Herdr heads a mod's pane with its folder name. A name the person gave stays.
      await cx.sleep(200);
      for (const p of panes()) if (p.mod === "alphai" && !p.name) run("pane.rename", { pane: p.pane, name: "AlphAI" });
    });
    cx.spawn(async (cx) => {
      await this.findKey();
      cx.notify();
      await this.refresh(cx);
    });
    // Ages move once a minute, and the same tick asks for news when the last reply is 30 minutes old.
    cx.timer.every(60_000, (cx) => {
      if (window()?.visible === false) return;
      cx.spawn((cx) => this.refresh(cx));
      cx.notify();
    });
    cx.spawn(async (cx) => {
      for (;;) this.command(await nextCommand(), cx);
    });
  }

  field(placeholder, submit) {
    const input = InputState.new({ placeholder });
    input.on("submit", (_e, cx) => submit(cx));
    input.on("focus", (_e, cx) => { this.focusedInput = input; cx.notify(); });
    input.on("blur", (_e, cx) => { if (this.focusedInput === input) this.focusedInput = null; cx.notify(); });
    return input;
  }

  // ---- the key -----------------------------------------------------------

  /** The key saved here first, then the one alphai-tui already has. */
  async findKey() {
    const own = (await readTextFile(KEY_FILE()).catch(() => null))?.trim();
    if (own && isKey(own) && !refused.has(own)) { this.key = own; return; }
    const folder = window()?.platform === "windows" ? "AppData/Roaming" : ".config";
    const tui = keyFromTuiConfig(await readTextFile(`${home()}/${folder}/alphai-tui/config.toml`).catch(() => null));
    this.key = tui && !refused.has(tui) ? tui : null;
  }

  /** Windows has no chmod, and a home folder there is already closed to other accounts. */
  async restrict(mode, path) {
    if (window()?.platform === "windows") return;
    const { code } = await exec("chmod", [mode, path]);
    if (code !== 0) throw new Error("chmod failed");
  }

  saveKey(cx) {
    const typed = this.keyInput.value().trim();
    if (!isKey(typed)) {
      this.say("That does not look like an AlphAI key. It starts with ak_live_.", true);
      cx.notify();
      return;
    }
    cx.spawn(async (cx) => {
      try {
        // The folder is closed to others before the key lands in it, the file right after.
        const before = await readTextFile(KEY_FILE());
        if (before === null) await writeTextFile(KEY_FILE(), "", null);
        await this.restrict("700", KEY_DIR());
        await writeTextFile(KEY_FILE(), `${typed}\n`, before ?? "");
        await this.restrict("600", KEY_FILE());
      } catch {
        this.say("Could not save the key file.", true);
        cx.notify();
        return;
      }
      this.keyInput.set_value("");
      this.key = typed;
      refused.delete(typed);
      this.note = null;
      save("pause", null);
      await this.refresh(cx, { force: true });
    });
  }

  // ---- the news ----------------------------------------------------------

  tickers() {
    const list = shared(TICKERS);
    return Array.isArray(list) ? list : DEFAULT_TICKERS;
  }

  /** The timer asks for the whole list only. A click may also ask for the chosen ticker. */
  async refresh(cx, { force = false, clicked = force } = {}) {
    if (this.key === undefined) return;
    if (this.key === null) await this.findKey(); // alphai-tui may have been set up since
    if (this.key && this.tickers().length) {
      await this.fetchBrief(cx, "all", this.tickers(), force);
      if (clicked && this.selected && needsOwn(load("briefs", {}), this.selected, Date.now())) {
        await this.fetchBrief(cx, this.selected, [this.selected], false);
      }
    }
    cx.notify();
  }

  async fetchBrief(cx, scope, asked, force) {
    const now = Date.now();
    const pause = load("pause", null);
    // A click may try again during a pause: a refused request costs nothing, and the plan may have changed.
    if (pause && now < pause.until && !(force && now - pause.at > REFRESH_GAP_MS)) return;
    const kept = load("briefs", {})[scope];
    if (force ? kept && now - kept.at < REFRESH_GAP_MS && isFresh(kept, asked, now) : isFresh(kept, asked, now)) return;
    if (now - (running.get(scope) ?? 0) < 30_000) return;
    running.set(scope, now);
    this.loading = true;
    cx.notify();
    let status = 0;
    let body = null;
    try {
      const reply = await fetch(requestUrl(asked), {
        headers: { Authorization: `Bearer ${this.key}`, "User-Agent": `alphai-herdr/${VERSION}`, Accept: "application/json" },
      });
      status = reply.status;
      body = await reply.json().catch(() => null);
    } catch { /* no network: status stays 0 */ }
    running.delete(scope);
    this.loading = false;
    const at = Date.now();
    if (status === 200 && body) {
      save("briefs", dropOld({ ...load("briefs", {}), [scope]: { at, asked, ...pruneBrief(body) } }, at));
      save("pause", null);
    } else {
      const problem = refusal(status === 200 ? 0 : status, body, at);
      if (problem.key) {
        refused.add(this.key);
        this.key = null;
        this.say(`${problem.message} Paste another one.`, true);
      } else save("pause", { ...problem, at });
    }
    setShared(REVISION, at);
  }

  // ---- what the person does ----------------------------------------------

  say(text, bad = false) { this.note = { text, bad }; }

  select(ticker, cx) {
    this.selected = ticker;
    this.open = null;
    this.note = null;
    cx.spawn((cx) => this.refresh(cx, { clicked: true }));
    cx.notify();
  }

  toggle(uid, cx) {
    this.open = this.open === uid ? null : uid;
    this.note = null;
    cx.notify();
  }

  addTickers(cx) {
    const { good, bad } = parseTickers(this.tickerInput.value());
    const list = this.tickers();
    const added = good.filter((t) => !list.includes(t));
    if (list.length + added.length > MAX_TICKERS) this.say(`The list holds up to ${MAX_TICKERS} tickers.`, true);
    else {
      if (added.length) setShared(TICKERS, [...list, ...added]);
      this.tickerInput.set_value("");
      this.note = bad.length ? { text: `Not a ticker: ${bad.join(", ")}`, bad: true } : null;
      if (added.length) cx.spawn((cx) => this.refresh(cx));
    }
    cx.notify();
  }

  removeTicker(ticker, cx) {
    setShared(TICKERS, this.tickers().filter((t) => t !== ticker));
    if (this.selected === ticker) this.selected = null;
    this.note = null;
    cx.notify();
  }

  /** The agent a question would go to: the one last used here, else one in this tab, else in this space. */
  target() {
    const here = focused();
    const all = agents().filter((a) => a.space === here?.space);
    return all.find((a) => a.address === this.lastAgent)
      ?? all.find((a) => a.tab === here?.tab)
      ?? all.sort((a, b) => b.seq - a.seq)[0] ?? null;
  }

  ask(row, cx) {
    const text = question(row, this.tickerOf(row));
    if (!text) return;
    const agent = this.target();
    if (!agent || agent.status === "blocked") {
      // A waiting agent shows a menu, and pasted text could answer it.
      cx.write_to_clipboard(text);
      this.say(agent ? `${agent.program.name} is waiting for your answer, so the question is on the clipboard.` : "The question is on the clipboard. Paste it to your agent.");
      cx.notify();
      return;
    }
    cx.spawn(async (cx) => {
      const before = cx.read_from_clipboard();
      run("pane.focus", { terminal: agent.address });
      for (let i = 0; i < 20 && focused()?.terminal !== agent.address; i += 1) await cx.sleep(50);
      cx.write_to_clipboard(text);
      if (focused()?.terminal !== agent.address) {
        this.say(`Could not reach ${agent.program.name}. The question is on the clipboard.`, true);
        cx.notify();
        return;
      }
      run("terminal.paste");
      this.say(`The question is in ${agent.program.name}'s input. Press Enter there to send it.`);
      const said = this.note;
      cx.notify();
      await cx.sleep(400);
      if (before !== undefined && cx.read_from_clipboard() === text) cx.write_to_clipboard(before);
      await cx.sleep(15_000);
      if (this.note === said) { this.note = null; cx.notify(); }
    });
  }

  /** `alphai.<name>`, for keys.json and the command palette. */
  command(name, cx) {
    const rows = this.rows();
    const at = rows.findIndex((r) => r.uid === this.open);
    if (name === "refresh") cx.spawn((cx) => this.refresh(cx, { force: true }));
    else if (name === "edit") { this.editing = !this.editing; if (this.editing) this.tickerInput.focus(); }
    else if (name === "next" && rows.length) { this.open = rows[Math.min(at + 1, rows.length - 1)].uid; this.note = null; }
    else if (name === "prev" && rows.length) { this.open = rows[Math.max(at - 1, 0)].uid; this.note = null; }
    else if (name === "next-ticker" || name === "prev-ticker") {
      const tabs = [null, ...this.tickers()];
      const step = name === "next-ticker" ? 1 : tabs.length - 1;
      this.select(tabs[(tabs.indexOf(this.selected) + step) % tabs.length], cx);
    } else if (name === "ask" && rows.length) {
      const row = rows[Math.max(at, 0)];
      this.open = row.uid;
      this.ask(row, cx);
    } else if (name === "open" && at >= 0 && rows[at].link) cx.open_url(tagged(rows[at].link, "panel"));
    cx.notify();
  }

  // ---- drawing -----------------------------------------------------------

  rows() {
    return rowsFor(load("briefs", {}), this.tickers(), this.selected, Date.now());
  }

  /** The ticker a row is about here: the chosen one, else the first of the person's list. */
  tickerOf(row) {
    if (this.selected) return this.selected;
    return this.tickers().find((t) => row.tickers.includes(t) || row.asked.includes(t)) ?? row.tickers[0];
  }

  render(cx) {
    const t = theme();
    shared(REVISION);
    const agent = focused()?.agent;
    if (agent) this.lastAgent = agent;
    const root = v_flex().id("alphai").size_full().bg(t.chrome).text_color(t.foreground).text_size(12.5);
    if (this.key === undefined) return root;
    if (this.key === null) return root.child(this.header(t)).child(this.keyView(t)).child(this.footer(t));
    return root.child(this.header(t)).child(this.chips(t)).child(this.list(t)).child(this.footer(t));
  }

  button(t, id, label, main, onClick) {
    return h_flex().id(id).flex_none().h(26).px(10).items_center().rounded(6).text_size(12).cursor_pointer()
      .when(main, (el) => el.bg(t.solid).text_color(t.solid_foreground).hover((s) => s.opacity(0.88)))
      .when(!main, (el) => el.border_1().border_color(t.border).text_color(t.foreground).hover((s) => s.bg(t.hover)))
      .on_click((_e, cx) => onClick(cx)).child(label);
  }

  input(t, state) {
    return Input.new(state).h(30).px(8).rounded(6).border_1().bg(t.background).text_size(12).text_color(t.foreground)
      .border_color(this.focusedInput === state ? t.accent : t.input);
  }

  noteLine(t, note) {
    return div().text_size(11.5).text_color(note.bad ? t.ansi1 : t.muted).child(note.text);
  }

  header(t) {
    const all = load("briefs", {}).all;
    const pause = load("pause", null);
    const paused = pause && Date.now() < pause.until;
    return v_flex().flex_none().px(14).pt(12).pb(10).gap(6)
      .child(h_flex().items_center().gap(8)
        .child(svg(LOGO).flex_none().w(15).h(15).text_color(t.foreground))
        .child(div().flex_none().text_size(13.5).font_semibold().child("AlphAI"))
        .child(div().flex_1().min_w(0).truncate().text_size(11).text_color(t.dim)
          .child(!this.key ? "" : this.loading ? "Loading news…" : all ? `as of ${clock(all.at)}` : ""))
        .when(Boolean(this.key), (el) => el.child(h_flex().id("alphai-refresh").flex_none().w(22).h(22).items_center().justify_center().rounded(5)
          .cursor_pointer().text_color(t.muted).hover((s) => s.bg(t.hover).text_color(t.foreground))
          .on_click((_e, cx) => this.command("refresh", cx))
          .child(this.loading ? svg(REFRESH).w(13).h(13).text_color(t.muted).spin(900) : svg(REFRESH).w(13).h(13).text_color(t.muted)))))
      .when(Boolean(this.key) && Boolean(paused), (el) => el.child(div().text_size(11.5).text_color(t.blocked)
        .child(`${pause.message} Next try at ${clock(pause.until)}.`)));
  }

  chips(t) {
    const tickers = this.tickers();
    const unknown = new Set(load("briefs", {}).all?.unknown ?? []);
    const chip = (id, label, on, onClick) => h_flex().id(id).flex_none().h(24).px(9).items_center().gap(5).rounded(12)
      .text_size(11.5).cursor_pointer().border_1()
      .border_color(on ? t.selected : t.border).bg(on ? t.selected : t.chrome).text_color(on ? t.foreground : t.muted)
      .hover((s) => s.text_color(t.foreground).bg(on ? t.selected : t.hover))
      .on_click((_e, cx) => onClick(cx)).child(label);
    const row = h_flex().flex_wrap().gap(5)
      .when(!this.editing, (el) => el.child(chip("alphai-all", "All", !this.selected, (cx) => this.select(null, cx))))
      .children(tickers.map((ticker) => (this.editing
        ? chip(`alphai-x-${ticker}`, ticker, false, (cx) => this.removeTicker(ticker, cx)).child(div().text_color(t.dim).child("×"))
        : chip(`alphai-t-${ticker}`, ticker, this.selected === ticker, (cx) => this.select(ticker, cx))
          .when(unknown.has(ticker), (el) => el.child(div().text_color(t.blocked).child("?"))))))
      .child(chip("alphai-edit", this.editing ? "Done" : "+", this.editing, (cx) => {
        this.editing = !this.editing;
        this.note = null;
        if (this.editing) this.tickerInput.focus();
        cx.notify();
      }));
    return v_flex().flex_none().px(14).pb(10).gap(8).border_b(1).border_color(t.border).child(row)
      .when(this.editing, (el) => el.child(this.input(t, this.tickerInput)))
      .when(Boolean(this.note) && !this.open, (el) => el.child(this.noteLine(t, this.note)))
      .when(unknown.has(this.selected), (el) => el.child(this.noteLine(t, { text: `AlphAI does not know ${this.selected}. For crypto use BTC-USD.` })));
  }

  signOf(t, sentiment) {
    if (sentiment === "negative") return { mark: "▼", color: t.ansi1 };
    if (sentiment === "positive") return { mark: "▲", color: t.ansi2 };
    return { mark: "•", color: t.dim };
  }

  row(t, row, now) {
    const open = this.open === row.uid;
    const main = this.tickerOf(row);
    const shown = row.tickers.length > 1 ? [...row.tickers].sort((a, b) => (b === main) - (a === main)).slice(0, 3) : row.tickers;
    const signs = shown.map((ticker) => {
      const sentiment = row.signs[ticker];
      const sign = this.signOf(t, sentiment);
      return h_flex().flex_none().gap(4).items_center()
        .child(div().font_semibold().text_size(12).child(ticker))
        .when(Boolean(sentiment), (el) => el.child(div().text_size(11).text_color(sign.color)
          .child(shown.length > 1 ? sign.mark : `${sign.mark} ${sentiment}`)));
    });
    return v_flex().flex_none().border_b(1).border_color(t.border).when(open, (el) => el.bg(t.raised))
      .child(v_flex().id(`alphai-row-${row.uid}`).px(14).py(9).gap(3).cursor_pointer()
        .when(!open, (el) => el.hover((s) => s.bg(t.hover)))
        .on_click((_e, cx) => this.toggle(row.uid, cx))
        .child(h_flex().items_center().gap(10).children(signs)
          .child(div().flex_1())
          .child(div().flex_none().text_size(11).text_color(t.dim).child(age(row.at, now)))
          .when(row.score !== null, (el) => el.child(div().flex_none().text_size(11)
            .text_color(row.score >= 7 ? t.foreground : t.dim).child(`${row.score}/10`))))
        .child(div().w_full().whitespace_normal().text_color(open || row.score >= 7 ? t.foreground : t.muted).child(row.title)))
      .when(open, (el) => el.child(this.card(t, row)));
  }

  card(t, row) {
    const agent = this.target();
    return v_flex().px(14).pb(12).gap(9)
      .when(Boolean(row.summary), (el) => el.child(div().w_full().whitespace_normal().text_size(12).text_color(t.muted).child(row.summary)))
      .child(div().text_size(11).text_color(t.dim).child(row.filing ? `SEC filing · ${row.source}` : row.source))
      .when(Boolean(row.link), (el) => el.child(h_flex().gap(7).flex_wrap()
        .child(this.button(t, "alphai-ask", agent ? `Ask ${agent.program.name}` : "Copy a question", true, (cx) => this.ask(row, cx)))
        .child(this.button(t, "alphai-open", "Open on AlphAI", false, (cx) => cx.open_url(tagged(row.link, "panel"))))))
      .when(Boolean(this.note), (el) => el.child(this.noteLine(t, this.note)));
  }

  list(t) {
    const now = Date.now();
    const briefs = load("briefs", {});
    const rows = this.rows();
    const tickers = this.tickers();
    const about = this.selected ?? "these tickers";
    const empty = !tickers.length ? "Add a ticker to see its news."
      : this.loading || !briefs.all ? "" : `No news about ${about} in the last 24 hours.`;
    return v_flex().id("alphai-list").flex_1().min_h(0).overflow_y_scrollbar()
      .children(rows.map((row) => this.row(t, row, now)))
      .when(!rows.length && Boolean(empty), (el) => el.child(div().px(14).py(12).text_color(t.dim).child(empty)))
      .when(!this.selected && rows.length >= LIMIT && Boolean(briefs.all?.truncated), (el) => el.child(
        div().px(14).py(10).text_size(11).text_color(t.dim).child(`Top ${rows.length} stories. Pick a ticker for more.`)));
  }

  keyView(t) {
    return v_flex().id("alphai-key").flex_1().min_h(0).overflow_y_scrollbar().px(14).pt(6).gap(12)
      .child(div().w_full().whitespace_normal().text_color(t.muted)
        .child("News for your tickers beside your agents, each story scored and marked positive or negative. It needs an AlphAI key, and a free one is enough."))
      .child(h_flex().child(this.button(t, "alphai-get-key", "Get a free key", true, (cx) => cx.open_url(tagged(KEY_PAGE, "key")))))
      .child(this.input(t, this.keyInput))
      .child(h_flex().child(this.button(t, "alphai-save-key", "Save the key", false, (cx) => this.saveKey(cx))))
      .when(Boolean(this.note), (el) => el.child(this.noteLine(t, this.note)))
      .child(div().w_full().whitespace_normal().text_size(11).text_color(t.dim)
        .child("The key stays in a file on this computer that only you can read, and is sent only to api.alphai.io. If alphai-tui is set up here, its key is used."));
  }

  footer(t) {
    return div().id("alphai-site").w_full().flex_none().whitespace_normal().px(14).py(9).border_t(1).border_color(t.border).cursor_pointer()
      .text_size(10.5).text_color(t.dim).hover((s) => s.text_color(t.muted))
      .on_click((_e, cx) => cx.open_url(tagged(SITE, "footer")))
      .child("AI-generated analysis, not investment advice · alphai.io");
  }
}
