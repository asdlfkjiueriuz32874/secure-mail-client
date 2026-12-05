#!/bin/sh
# Prüft install.sh mit einem leeren Benutzerverzeichnis (ohne root):
# Installation, Wiederholung (idempotent), Deinstallation.
#
#   packaging/linux/test-install.sh <archiv.tar.gz>

set -eu

ARCHIVE=${1:?Archiv fehlt}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/home" "$WORK/x"
tar -xzf "$ARCHIVE" -C "$WORK/x"
DIR=$(find "$WORK/x" -mindepth 1 -maxdepth 1 -type d)

run() { env -i HOME="$WORK/home" PATH="/usr/bin:/bin" sh "$DIR/install.sh" "$@"; }
fail() { echo "FEHLER: $*" >&2; exit 1; }

H=$WORK/home
run >/dev/null
[ -x "$H/.local/bin/secure-mail-client" ] || fail "Programm fehlt"
[ -f "$H/.local/share/applications/secure-mail-client.desktop" ] || fail ".desktop fehlt"
[ -f "$H/.local/share/icons/hicolor/128x128/apps/secure-mail-client.png" ] || fail "Symbol fehlt"
grep -q "^Exec=$H/.local/bin/secure-mail-client$" "$H/.local/share/applications/secure-mail-client.desktop" || fail "Exec-Pfad falsch"
if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$H/.local/share/applications/secure-mail-client.desktop"
fi
# Zwischenspeicher der Systemwerkzeuge (*.cache) zählen nicht.
files() { (cd "$H" && find . -type f ! -name '*.cache' | sort); }
before=$(files)
run >/dev/null
after=$(files)
[ "$before" = "$after" ] || fail "zweiter Lauf ändert die Dateiliste"
run --uninstall >/dev/null
[ ! -e "$H/.local/bin/secure-mail-client" ] || fail "Programm nicht entfernt"
[ ! -e "$H/.local/share/applications/secure-mail-client.desktop" ] || fail ".desktop nicht entfernt"
left=$(files | wc -l)
[ "$left" -eq 0 ] || fail "nach Deinstallation bleiben $left Dateien"
if run --bogus >/dev/null 2>&1; then fail "unbekannte Option angenommen"; fi
echo "install.sh: Installation, Wiederholung und Deinstallation in Ordnung"
