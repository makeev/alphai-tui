# Records assets/demo.gif for the README. Run `vhs demo.tape` from the
# repo root after `cargo build --release`, with an AlphAI key configured; one
# take costs one price request per ticker (the poll interval is parked at
# 900s: Yahoo rate-limits by IP) and about eight AlphAI requests.
#
# The app wears dracula and the terminal wears the matching theme: the
# gutters between the tinted panels are the terminal's own background, so
# the two have to agree.
# Prices come from the keyless source, which is what a first run gets.
#
# The Portfolio scene needs holdings, and those live in the config. The
# take builds a throwaway one (the AlphAI key, lifted out of the real
# config, and three invented holdings) and points XDG_CONFIG_HOME at it.
# Nothing else is copied on purpose: a watchlist and real positions are
# private, and this recording ends up in a public README.

Output assets/demo.gif

Set Theme "Dracula"
Set FontSize 14
Set Width 1200
Set Height 700
Set Padding 12
Set Framerate 12
Set TypingSpeed 40ms

Hide
# The throwaway config below holds an API key: keep it private from the
# moment it exists.
Type "umask 077"
Enter
Type `mkdir -p /tmp/alphaidemo/alphai-tui`
Enter
Type `printf '[keys]\n' > /tmp/alphaidemo/alphai-tui/config.toml`
Enter
Type `grep -m1 ^alphai.= ~/.config/alphai-tui/config.toml >> /tmp/alphaidemo/alphai-tui/config.toml`
Enter
Type `printf '\n[[positions]]\nsymbol = "MSFT"\nqty = 12\navg_price = 401.30\n\n[[positions]]\nsymbol = "AAPL"\nqty = 40\navg_price = 232.10\n\n[[positions]]\nsymbol = "META"\nqty = 15\navg_price = 702.80\n' >> /tmp/alphaidemo/alphai-tui/config.toml`
Enter
Type `export XDG_CONFIG_HOME=/tmp/alphaidemo; clear`
Enter

# The launch and the first load happen off camera: the first frame of the
# gif is what GitHub shows before it plays (and what a reader with reduced
# motion sees for good), so it has to be the loaded dashboard, not a shell
# prompt.
Type "./target/release/alphai-tui --hide-source --theme dracula --source yahoo --every 900 --range 1mo --interval 60m AAPL AVGO TSLA MSFT META"
Enter
Sleep 8s
Show

# Split: the chart with the news marks, the ticker's news and the watchlist
# with the lead story under each name; x turns it into the overview, a line
# per ticker, and on through the big chart back to the desk
Sleep 4s
Down
Sleep 2.5s
Up
Sleep 1s
Type "x"
Sleep 3.5s
Type "x"
Type "x"
Sleep 500ms

# Radar: who is in the news more than usual, across the market
Type "0"
Sleep 3s
Down
Sleep 1s
Down
Sleep 2s

# Enter opens the news of the ticker under the cursor, on the watchlist or
# not, and an arrow goes back to the watchlist
Enter
Sleep 3s
Right
Sleep 500ms

# News: the chart over the scored list, the full AI analysis beside them;
# the story under the cursor is the highlighted mark on the chart
Sleep 4.5s
Down
Sleep 1.5s
Down
Sleep 3s

# v reads it in place, under the chart
Type "v"
Sleep 3.5s
Type "v"
Sleep 1s

# f cycles the scope: the ticker's corporate events, market-wide with
# reprints collapsed, trending, and back to the ticker
Type "f"
Sleep 2s
Down
Sleep 400ms
Down
Sleep 2.5s
Type "f"
Sleep 4s
Type "f"
Sleep 2.5s
Type "f"
Sleep 1.5s

# Insider: a year of SEC Form 4 filings for AVGO, each sale labelled by
# why the insider sold, chart and stream
Right
Sleep 500ms
Type "5"
Sleep 4s
Type "g"
Sleep 3.5s

# Earnings: the last filing, read line by line
Type "6"
Sleep 1s
Left
Sleep 5s
PageDown
Sleep 3s

# Summary: the day's line over the watchlist as cards, then the heat map
Type "7"
Sleep 4s
Type "x"
Sleep 3s
Type "x"
Type "x"
Sleep 500ms

# Portfolio: the holdings, what they are worth and what they made
Type "8"
Sleep 4.5s

# Chart: candles with the moving averages, volume and RSI; t cycles ranges
Type "4"
Sleep 3s
Type "t"
Sleep 3.5s

# Back to the split view for the closing shot (no quit: the gif loops on
# the live dashboard, not on an empty shell)
Type "1"
Sleep 4s

# Off camera: quit and take the throwaway config away again.
Hide
Type "q"
Sleep 1s
Type `rm -rf /tmp/alphaidemo`
Enter
Sleep 1s
