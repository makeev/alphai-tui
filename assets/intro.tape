# Record the short README loop with cargo build --release --locked,
# then vhs assets/intro.tape from the repo root. Supply ALPHAI_API_KEY
# in the environment. The full tour is a separate recording in demo.tape.
# Check the selected stories against the visible bars before each take.
# On a quiet day, adjust the number of j presses to skip weekend headlines.
# The opening frame must have prices, volume, headlines and news marks.
# Inspect transitions for partial redraws before replacing the published GIF.

Output assets/intro.gif
Set Shell "bash"
Set Width 1580
Set Height 828
Set Padding 16
Set Theme "Dracula"
Set FontSize 18
Set Framerate 5
Set TypingSpeed 5ms

# Use a clean watchlist and cache. No keys or positions go in the file.
Hide
Type 'umask 077; shot=$(mktemp -d) || exit 1'
Enter
Type `trap 'rm -rf "$shot"' EXIT`
Enter
Type `printf '[ui]\nnews_min_score = 7\n[chart]\nrsi = false\nvolume = true\n' > "$shot/config.toml"`
Enter
Type 'clear'
Enter
Type 'env -u NO_COLOR HOME="$shot" XDG_CACHE_HOME="$shot" ./target/release/alphai-tui --config "$shot/config.toml" --hide-source --theme dracula --source yahoo --every 900 --range 1mo --interval 60m AAPL TSLA AMZN MSFT'
Enter
Sleep 12s
Show

# Split on its desk, then select two headlines on different candles.
Sleep 3s
Type@1ms "2jj"
Sleep 1800ms
Down
Sleep 1800ms

# Read the second story in place and loop back to the same chart.
Type "v"
Sleep 3600ms
Type "v"
Sleep 800ms
Type "1"
Sleep 800ms
Hide
Type "q"
Sleep 1s
