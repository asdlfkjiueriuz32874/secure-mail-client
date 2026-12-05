#!/bin/sh
# Installiert den Secure Mailclient ohne root nach ~/.local.
#
#   ./install.sh               installieren oder aktualisieren
#   ./install.sh --uninstall   entfernen (Einstellungen und Tresor bleiben)
#
# Ziele (XDG): Programm nach ~/.local/bin, Startmenü-Eintrag nach
# ~/.local/share/applications, Symbol nach ~/.local/share/icons/hicolor.
# Mehrfaches Ausführen ist unschädlich. Kein sudo nötig.
#
# Voraussetzung: WebKitGTK 4.1 (z. B. Debian/Ubuntu: libwebkit2gtk-4.1-0,
# Fedora: webkit2gtk4.1). Fehlt es, meldet das Skript das nur.

set -eu

NAME=secure-mail-client
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
BIN=$HOME/.local/bin
APPS=$DATA/applications
ICONS=$DATA/icons/hicolor

if [ "$(id -u)" = 0 ]; then
  echo "Bitte als normaler Benutzer ausführen (ohne root/sudo)." >&2
  exit 1
fi

refresh() {
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPS" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$ICONS" >/dev/null 2>&1 || true
  fi
}

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN/$NAME" "$APPS/$NAME.desktop"
  for size in 32x32 64x64 128x128 256x256; do
    rm -f "$ICONS/$size/apps/$NAME.png"
  done
  refresh
  echo "Entfernt. Einstellungen und Tresor bleiben erhalten."
  exit 0
fi

if [ -n "${1:-}" ]; then
  echo "Unbekannte Option: $1 (erlaubt: --uninstall)" >&2
  exit 2
fi

for f in "$NAME" "$NAME.desktop" icons/128x128.png; do
  [ -f "$HERE/$f" ] || { echo "Datei fehlt im Archiv: $f" >&2; exit 1; }
done

mkdir -p "$BIN" "$APPS"
# Erst kopieren, dann umbenennen: ein laufendes Programm bleibt intakt.
install -m 0755 "$HERE/$NAME" "$BIN/.$NAME.neu"
mv -f "$BIN/.$NAME.neu" "$BIN/$NAME"

sed "s|^Exec=.*|Exec=$BIN/$NAME|" "$HERE/$NAME.desktop" > "$APPS/.$NAME.desktop.neu"
chmod 0644 "$APPS/.$NAME.desktop.neu"
mv -f "$APPS/.$NAME.desktop.neu" "$APPS/$NAME.desktop"

for size in 32x32 64x64 128x128 256x256; do
  if [ -f "$HERE/icons/$size.png" ]; then
    mkdir -p "$ICONS/$size/apps"
    install -m 0644 "$HERE/icons/$size.png" "$ICONS/$size/apps/$NAME.png"
  fi
done
refresh

echo "Installiert: $BIN/$NAME"
case ":${PATH}:" in
  *":$BIN:"*) ;;
  *) echo "Hinweis: $BIN ist nicht im PATH; Start über das Startmenü oder mit vollem Pfad." ;;
esac
if command -v ldconfig >/dev/null 2>&1 && ! ldconfig -p 2>/dev/null | grep -q 'libwebkit2gtk-4.1'; then
  echo "Hinweis: WebKitGTK 4.1 scheint zu fehlen (z. B. Paket libwebkit2gtk-4.1-0)."
fi
