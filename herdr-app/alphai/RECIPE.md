# AlphAI stock news

Today's news for the stocks you follow, in a pane beside your agents. Every story has a score from 1 to 10 and a mark for whether it reads as positive or negative for the ticker. Click a story for its summary, then put a question about it into your agent's input with one button. It needs an [AlphAI](https://alphai.io/?utm_source=herdr&utm_medium=mod&utm_campaign=recipe) key, and a free one is enough.

![AlphAI stock news](preview.png)

## What you see

One pane, 340px wide by default and usable from about 230px. It takes every color from the person's theme and reads well in light and dark ones. Top to bottom:

- **Header:** the AlphAI mark and name, the time of the last reply (`as of 10:02`) and a round refresh button. While news is loading the icon turns. When a request was refused, one line in the `blocked` color says why and when the panel tries again.
- **Tickers:** a row of pills that wraps. `All` comes first, then the person's tickers (NVDA, TSLA, MU, AAPL and MSFT to begin with), then `+`. The chosen pill is filled with `selected`. A ticker AlphAI does not know has a `?`.
- **Stories:** one row each, divided by a 1px `border` line. The first line holds the ticker in semibold, its mark (`▲ positive` in `ansi2`, `▼ negative` in `ansi1`, `• neutral` in `dim`), the age (`2h`) and the score (`7/10`). The headline follows and wraps. Stories scored 7 and up have a brighter headline. A story about several of the person's tickers shows up to three of them, each with its own mark.
- **Open story:** the row gets the `raised` background, a summary of a few sentences, the source's domain and two buttons: `Ask Claude Code` (named after the agent it would go to) and `Open on AlphAI`.
- **Footer:** `AI-generated analysis, not investment advice · alphai.io`.

Without a key the pane shows one paragraph, `Get a free key`, a masked field and `Save the key`.

There are no prices. Other mods do prices well.

## How it behaves

- Stories cover the last 24 hours, highest score first and newest first within a score.
- A click on a story opens it and closes the one that was open. A click on a ticker shows only its stories.
- `+` turns the pills into an editor: click a ticker to remove it, type others separated by spaces or commas and press Enter, then `Done`. The list holds up to 20 and every copy of the panel shares it.
- **Ask** goes to the agent used last in this space, else one in this tab, else the latest one in the space. The panel focuses that agent and pastes a single line: `Read <link to the story on alphai.io> and tell me what it means for NVDA. Use the AlphAI MCP (alphai.io/mcp) if you have it.` It never presses Enter. The headline is left out on purpose, because it is text from elsewhere.
- An agent that is working or idle gets the question in its input. A blocked agent is showing a question of its own, so the panel only copies the text and says so. With no agent in the space the button reads `Copy a question`.
- The news is asked for again when the last reply is 30 minutes old and the window is visible. That is at most 48 requests a day without a click. A click on a ticker may add one when the shared reply was cut short. A free key allows 100 a day, shared with everything else that uses it.
- Replies are kept, so another copy, a reload or a restart does not ask again.
- A refused key is not tried again until the person saves one or restarts Herdr. After the daily limit the panel waits for 00:00 UTC and keeps the last list on screen.
- The command palette has `AlphAI: open the panel` and `AlphAI: refresh the news`. For `keys.json` there are also `alphai.next`, `alphai.prev`, `alphai.next-ticker`, `alphai.prev-ticker`, `alphai.ask`, `alphai.open` and `alphai.edit`.

## Built from

- `mods/alphai/main.js`: the view. `mods/alphai/brief.js`: the request, the checks on the reply, the cache rules and the question, with no Herdr imports. Its tests are in `tests/herdr_mod.test.mjs` at the top of the repository.
- `mods/alphai/logo.svg` is the AlphAI mark, `refresh.svg` was drawn for this mod. Both are tinted with the text color.
- Network: `GET https://api.alphai.io/api/news/brief/` with `tickers`, `hours=24` and `limit=20`, the key in the `Authorization` header and `alphai-herdr/<version>` as the user agent. Nothing else is contacted. [API reference](https://alphai.io/developers?utm_source=herdr&utm_medium=mod&utm_campaign=recipe).
- From `herdr`: `agents`, `focused`, `panes`, `run`, `shared`, `setShared`, `nextCommand`, `readTextFile`, `writeTextFile`, `exec`, `theme`, `window`, `home`, `appHome`, `checking`. Commands it runs: `pane.focus`, `pane.rename`, `terminal.paste`.
- `shared("alphai.tickers")` holds the ticker list. `localStorage` holds the last replies and the current pause.

## Watch out

- **What it reads:** the key saved in the panel, else the `alphai` key under `[keys]` in alphai-tui's `config.toml` (`~/.config/alphai-tui/`, on Windows `%APPDATA%\alphai-tui\`). Only that value is used.
- **What it writes:** a key typed into the panel goes to `data/alphai/key` in Herdr's folder. On macOS and Linux it runs `chmod` twice so only the person can read it. The key is sent only to `api.alphai.io`.
- **The clipboard:** Ask puts the question on the clipboard, pastes it and puts the earlier text back. Only plain text comes back, so a copied image or file is lost.
- Not every agent can open the link. Claude Code reads the page. Codex could not open it in our test, and read the story through the AlphAI MCP instead.
- Herdr's own layouts do not dock new mods. Open the panel from the palette or with `herdr-app do pane.split --direction right --mod alphai`. A personal layout docks it on the right by itself.
- Herdr heads a mod's pane with the folder name, so the panel names its pane `AlphAI` unless the person already named it.
- `fetch` in a mod gives no response headers. The length of a pause comes from `extra.retry_after_seconds` in the reply.
- Made and tested on macOS with Herdr 0.1.21. Linux and Windows should work and have not been tried.

## Done when

- `herdr-app check mods/alphai` passes.
- With a key, `All` fills with scored stories within a few seconds, and choosing a ticker leaves only its stories.
- With an idle agent beside it, Ask leaves the question in the agent's input, not sent, and the text copied earlier is back on the clipboard.
- With a blocked agent, Ask changes nothing in the agent's terminal.
- Closing and opening the panel within 30 minutes sends no request.
