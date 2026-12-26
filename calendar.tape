# Shoots assets/calendar.png: the macro releases beside the reports of a
# watchlist picked for its dates, two companies that have just reported and
# the rest reporting soon. Pick other tickers when these dates have passed.
# Run `vhs calendar.tape` from the repo root after `cargo build --release`,
# with an AlphAI key configured. One take is ten price requests and about
# ten AlphAI ones: the feed, the dates, the macro calendar and the reads.
#
# Same terminal as shots.tape, which also explains the vhs quirks and the
# throwaway config.

Output assets/out.gif

Set Theme "Dracula"
Set FontSize 28
Set Width 2400
Set Height 1300
Set Padding 20
Set Framerate 4
Set TypingSpeed 20ms

Hide
Type "umask 077"
Enter
Type `printf '[keys]\n' > /tmp/alphaicalendar.toml`
Enter
Type `grep -m1 ^alphai.= ~/.config/alphai-tui/config.toml >> /tmp/alphaicalendar.toml`
Enter
Type `clear`
Enter
Type "env -u NO_COLOR ./target/release/alphai-tui --config /tmp/alphaicalendar.toml --hide-source --theme dracula --source yahoo --every 900 --range 1mo --interval 60m AAPL PAYX KBH STZ DAL TSM JPM BAC UNH BTC-USD"
Enter
Sleep 6s
Type "9"
# The dates and the reads are fetched one at a time.
Sleep 45s
Show
Sleep 1s
Screenshot assets/calendar.png
Sleep 5s

Hide
Type "q"
Sleep 1s
Type `rm -f /tmp/alphaicalendar.toml`
Enter
Sleep 1s
