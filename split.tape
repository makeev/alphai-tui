# Shoots assets/split.png, the desk that Split opens on: the chart, the
# selected ticker's news in a column of its own and the watchlist, with the
# top story open under a short list. The arrows are on the news, so the chart
# marks the selected story; pick one with a high score by the count of Down.
# Run `vhs split.tape` from the repo root after `cargo build --release`, with
# an AlphAI key configured. One take is three price requests and three AlphAI
# ones.
#
# 2400x1500 at font size 24 gives a 161x50 terminal, tall enough for the top
# story. The window is hourly bars, so that both sessions and the news marks
# are in the frame. See shots.tape for the vhs quirks and for why the config
# is a throwaway one.

Output assets/out.gif

Set Theme "Dracula"
Set FontSize 24
Set Width 2400
Set Height 1500
Set Padding 20
Set Framerate 4
Set TypingSpeed 20ms

Hide
Type "umask 077"
Enter
Type `printf '[keys]\n' > /tmp/alphaisplit.toml`
Enter
Type `grep -m1 ^alphai.= ~/.config/alphai-tui/config.toml >> /tmp/alphaisplit.toml`
Enter
Type `clear`
Enter
Type "env -u NO_COLOR ./target/release/alphai-tui --config /tmp/alphaisplit.toml --hide-source --theme dracula --source yahoo --every 900 --range 1mo --interval 60m AAPL TSLA AMZN"
Enter
Sleep 12s
Left
Sleep 500ms
Down 7
Sleep 2s
Show
Sleep 1s
Screenshot assets/split.png
Sleep 5s

Hide
Type "q"
Sleep 1s
Type `rm -f /tmp/alphaisplit.toml`
Enter
Sleep 1s
