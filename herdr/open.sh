#!/bin/sh
# Opens one of the panes declared in herdr-plugin.toml: open.sh <pane id>.
exec "${HERDR_BIN_PATH:-herdr}" plugin pane open \
  --plugin "${HERDR_PLUGIN_ID:-alphai-tui}" --entrypoint "$1" --focus
