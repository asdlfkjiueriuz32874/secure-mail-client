#!/bin/sh
# Baut das portable Linux-Archiv (tar.gz) aus einem fertigen Release-Build.
#
#   packaging/linux/make-tarball.sh <version> <ausgabeordner>
#
# Erwartet target/release/secure-mail-client und src-tauri/icons/.
# Inhalt: Programm, .desktop, Symbole, install.sh, LIESMICH.txt.

set -eu

VERSION=${1:?Version fehlt}
OUT=${2:?Ausgabeordner fehlt}
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
NAME=secure-mail-client
DIR=Secure-Mailclient-$VERSION-linux-x86_64

case "$VERSION" in
  *[!0-9A-Za-z.-]*) echo "Ungültige Version: $VERSION" >&2; exit 1 ;;
esac

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/$DIR/icons" "$OUT"

install -m 0755 "$ROOT/target/release/$NAME" "$TMP/$DIR/$NAME"
install -m 0644 "$ROOT/packaging/linux/$NAME.desktop" "$TMP/$DIR/$NAME.desktop"
install -m 0755 "$ROOT/packaging/linux/install.sh" "$TMP/$DIR/install.sh"
install -m 0644 "$ROOT/src-tauri/icons/32x32.png" "$TMP/$DIR/icons/32x32.png"
install -m 0644 "$ROOT/src-tauri/icons/64x64.png" "$TMP/$DIR/icons/64x64.png"
install -m 0644 "$ROOT/src-tauri/icons/128x128.png" "$TMP/$DIR/icons/128x128.png"
install -m 0644 "$ROOT/src-tauri/icons/128x128@2x.png" "$TMP/$DIR/icons/256x256.png"
cat > "$TMP/$DIR/LIESMICH.txt" <<TXT
Secure Mailclient $VERSION für Linux (x86_64), ohne root installierbar.

Installieren:   ./install.sh
Entfernen:      ./install.sh --uninstall

Voraussetzung: WebKitGTK 4.1 (Debian/Ubuntu: libwebkit2gtk-4.1-0).
Unsignierter Prototyp-Build.
TXT

# Feste Reihenfolge und Zeitstempel: gleicher Inhalt ergibt gleiches Archiv.
tar --sort=name --owner=0 --group=0 --numeric-owner \
  --mtime="@${SOURCE_DATE_EPOCH:-0}" \
  -C "$TMP" -czf "$OUT/$DIR.tar.gz" "$DIR"
echo "$OUT/$DIR.tar.gz"
