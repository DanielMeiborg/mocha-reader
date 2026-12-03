#!/bin/sh
# Builds and installs Mocha Reader for the current user (PREFIX=/usr/local for everyone):
#   $PREFIX/bin/mocha-reader                                   the reader
#   $PREFIX/share/applications/com.danielmeiborg.MochaReader.desktop   app launcher / "Open With"
#   $PREFIX/share/icons/hicolor/scalable/apps/...svg         the app icon
#   $PREFIX/share/metainfo/...metainfo.xml                   software-centre description
#   ~/.local/share/sushi/plugins-1/mocha-reader.js             space-bar preview in GNOME Files
set -e
cd "$(dirname "$0")"
PREFIX="${PREFIX:-$HOME/.local}"
ID=com.danielmeiborg.MochaReader
cargo build --release
# Remove what the app installed under its old name (ctp-reader / Catppuccin Reader).
OLD=io.github.catppuccin_reader
rm -f "$PREFIX/bin/ctp-reader" "$PREFIX/share/applications/$OLD.desktop" "$PREFIX/share/icons/hicolor/scalable/apps/$OLD.svg" \
    "$PREFIX/share/metainfo/$OLD.metainfo.xml" "$HOME/.local/share/sushi/plugins-1/ctp-reader.js"
install -Dm755 target/release/mocha-reader "$PREFIX/bin/mocha-reader"
install -Dm644 data/$ID.svg "$PREFIX/share/icons/hicolor/scalable/apps/$ID.svg"
install -Dm644 data/$ID.metainfo.xml "$PREFIX/share/metainfo/$ID.metainfo.xml"
mkdir -p "$PREFIX/share/applications"
sed "s|@BIN@|$PREFIX/bin/mocha-reader|" data/$ID.desktop.in > "$PREFIX/share/applications/$ID.desktop"
install -Dm644 sushi/mocha-reader.js "$HOME/.local/share/sushi/plugins-1/mocha-reader.js"
gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" 2>/dev/null || true
update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
# Sushi keeps running for a few seconds after a preview; restart it so the plugin is picked up.
pkill -f '^(/usr/bin/gjs[^ ]* )?/usr/lib/org[.]gnome[.]NautilusPreviewer' 2>/dev/null || true
echo "Installed mocha-reader $(./target/release/mocha-reader --version | cut -d' ' -f2). Make it the default PDF app with:"
echo "  xdg-mime default $ID.desktop application/pdf"
