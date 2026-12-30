#!/bin/sh
# Runs once when Herdr installs or updates the plugin: downloads the
# alphai-tui release binary for this platform into herdr/bin and checks its
# SHA-256. Without a prebuilt binary an alphai-tui already on PATH will do.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
releases="https://github.com/makeev/alphai-tui/releases"

give_up() {
  echo "alphai-tui: $1" >&2
  if command -v alphai-tui >/dev/null 2>&1; then
    echo "Using the installed $(command -v alphai-tui)." >&2
    exit 0
  fi
  echo "Install it first (https://github.com/makeev/alphai-tui#install)," >&2
  echo "then run this again: herdr plugin install makeev/alphai-tui" >&2
  exit 1
}

get() {
  curl --proto '=https' --tlsv1.2 -fsSL --retry 2 -o "$2" "$1"
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) triple=aarch64-apple-darwin ;;
  Darwin/x86_64) triple=x86_64-apple-darwin ;;
  Linux/aarch64 | Linux/arm64) triple=aarch64-unknown-linux-gnu ;;
  Linux/x86_64) triple=x86_64-unknown-linux-gnu ;;
  *) give_up "no prebuilt binary for $(uname -s) $(uname -m)" ;;
esac
command -v curl >/dev/null 2>&1 || give_up "curl is needed to download the binary"

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/../herdr-plugin.toml" | head -n 1)
archive="alphai-tui-$triple.tar.xz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# A version whose release is still building has no files yet; take the
# newest published one then.
base="$releases/download/v$version"
if ! get "$base/$archive.sha256" "$tmp/sum" 2>/dev/null; then
  base="$releases/latest/download"
  get "$base/$archive.sha256" "$tmp/sum" || give_up "could not reach GitHub releases"
fi
get "$base/$archive" "$tmp/$archive" || give_up "could not download $archive"

want=$(cut -d ' ' -f 1 "$tmp/sum")
[ -n "$want" ] && [ "$(sha256 "$tmp/$archive")" = "$want" ] ||
  give_up "the checksum of $archive does not match"

tar -xJf "$tmp/$archive" -C "$tmp" || give_up "could not unpack $archive (is xz installed?)"
"$tmp/alphai-tui-$triple/alphai-tui" --version ||
  give_up "the downloaded binary does not run on this system"
mkdir -p "$here/bin"
mv "$tmp/alphai-tui-$triple/alphai-tui" "$here/bin/alphai-tui"
