#!/bin/sh
# Starts alphai-tui inside a Herdr pane. Your own install wins, so the pane
# runs the version you update; the binary fetch.sh downloaded is the fallback.

# Herdr 0.9.5 focuses a new plugin tab without showing it (herdrdev/herdr#4283)
# and names it by its number, so the tab does both for itself.
if [ "${1:-}" = tab ] && [ -n "${HERDR_TAB_ID:-}" ]; then
  "${HERDR_BIN_PATH:-herdr}" tab rename "$HERDR_TAB_ID" AlphAI >/dev/null 2>&1
  "${HERDR_BIN_PATH:-herdr}" tab focus "$HERDR_TAB_ID" >/dev/null 2>&1
fi

if command -v alphai-tui >/dev/null 2>&1; then
  exec alphai-tui
fi
bundled="$(dirname "$0")/bin/alphai-tui"
if [ -x "$bundled" ]; then
  exec "$bundled"
fi
echo "alphai-tui was not found."
echo "Install it with: brew install makeev/tap/alphai-tui"
echo "Other ways: https://github.com/makeev/alphai-tui#install"
printf 'Press Enter to close. '
read -r _
exit 1
