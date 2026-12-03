#!/bin/sh
# Builds and installs Catppuccin Reader for the current user (PREFIX=/usr/local for everyone):
#   $PREFIX/bin/ctp-reader                                   the reader
#   $PREFIX/share/applications/io.github.catppuccin_reader.desktop   app launcher / "Open With"
#   $PREFIX/share/icons/hicolor/scalable/apps/...svg         the app icon
#   $PREFIX/share/metainfo/...metainfo.xml                   software-centre description
#   ~/.local/share/sushi/plugins-1/ctp-reader.js             space-bar preview in GNOME Files
set -e
cd "$(dirname "$0")"
PREFIX="${PREFIX:-$HOME/.local}"
ID=io.github.catppuccin_reader
cargo build --release
install -Dm755 target/release/ctp-reader "$PREFIX/bin/ctp-reader"
install -Dm644 data/$ID.svg "$PREFIX/share/icons/hicolor/scalable/apps/$ID.svg"
install -Dm644 data/$ID.metainfo.xml "$PREFIX/share/metainfo/$ID.metainfo.xml"
mkdir -p "$PREFIX/share/applications"
sed "s|@BIN@|$PREFIX/bin/ctp-reader|" data/$ID.desktop.in > "$PREFIX/share/applications/$ID.desktop"
install -Dm644 sushi/ctp-reader.js "$HOME/.local/share/sushi/plugins-1/ctp-reader.js"
gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" 2>/dev/null || true
update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
# Sushi keeps running for a few seconds after a preview; restart it so the plugin is picked up.
pkill -f '^(/usr/bin/gjs[^ ]* )?/usr/lib/org[.]gnome[.]NautilusPreviewer' 2>/dev/null || true
echo "Installed ctp-reader $(./target/release/ctp-reader --version | cut -d' ' -f2). Make it the default PDF app with:"
echo "  xdg-mime default $ID.desktop application/pdf"
