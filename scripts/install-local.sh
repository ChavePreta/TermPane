#!/bin/sh
# Builds TermPane and installs it over the copy in /Applications while the old
# one keeps running. The running app switches to the new build on
# TermPane -> Restart TermPane (tabs, groups and Claude sessions come back).
# TERMPANE_APP_DIR overrides the install folder.
set -eu

if [ "$(uname)" != "Darwin" ]; then
  echo "install-local: macOS only" >&2
  exit 1
fi

cd "$(dirname "$0")/.."
app_dir="${TERMPANE_APP_DIR:-/Applications}"
src="src-tauri/target/release/bundle/macos/TermPane.app"
dest="$app_dir/TermPane.app"

npm run tauri build -- --bundles app

# Copy beside the old app first, so the swap itself is instant.
rm -rf "$dest.new"
ditto "$src" "$dest.new"
rm -rf "$dest"
mv "$dest.new" "$dest"

version=$(node -p "require('./package.json').version")
echo "Installed TermPane $version to $dest."
echo "Switch to it with TermPane -> Restart TermPane."
