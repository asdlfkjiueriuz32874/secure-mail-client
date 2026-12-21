# Aktualisierung beim Start (Feature 28)

## Ablauf

1. **Start:** Liegt ein geladenes Update bereit (`<App-Daten>/update/bereit.json`), prüft der Kern die Datei erneut per SHA-256 und installiert sie, bevor der Tresor geöffnet wird. Danach startet die neue Version an Stelle der alten, mit denselben Argumenten (Autostart bleibt ausgeblendet und gesperrt).
2. **Fehlschlag:** Die bisherige Version läuft weiter. Der Grund steht in Einstellungen → Sicherheit → Aktualisierung. Diese Version wird nicht erneut versucht; eine neuere schon.
3. **Suche:** Danach fragt der Kern einmal die Release-Liste ab (`GET https://api.github.com/repos/h2-invent-smc/secure-mail-client/releases`, inkl. Prerelease, ohne Entwürfe). Bei einer höheren Version lädt er die passende Datei, prüft Größe und SHA-256 und meldet „bereit“.
4. **Hinweis:** Die Oberfläche zeigt einen Hinweis unten rechts, einmal je Version. „Jetzt neu starten“ in den Einstellungen installiert sofort, sonst beim nächsten Start.

Es gibt keine periodische Prüfung und keinen automatischen Neustart. Offline, Rate Limit, falsche Prüfsumme oder ein abgebrochener Download blockieren den Start nicht. Ist ein Relay eingestellt, läuft die Abfrage darüber (wie Kalender-Abos).

## Prüfungen an der Vertrauensgrenze

Release-Liste, Release-Text und Dateien gelten als fremde Eingabe.

| Prüfung | Regel |
| --- | --- |
| Version | Tag genau `X.Y.Z` (Ziffern), höher als die laufende |
| Datei | Name genau `Secure-Mailclient-<tag>-<plattform>` |
| Adresse | genau `https://github.com/<repo>/releases/download/<tag>/<datei>` |
| Weiterleitungen | nur HTTPS zu `api.github.com`, `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`, höchstens 5 |
| Prüfsumme | genau eine Zeile `<64 hex>  <datei>` im Release-Text |
| Größe | höchstens 400 MiB und genau wie angekündigt; Release-Liste höchstens 4 MiB |
| TLS | Profil aus `docs/tls-profil.md`, Systemvertrauen |
| Pfade | bestimmt der Kern; `bereit.json` wird nur mit Dateinamen nach Schema angenommen |

## Installation je Plattform

| Installationsart (Erkennung) | Paket | Installation |
| --- | --- | --- |
| macOS: Programm liegt in `<X>.app/Contents/MacOS` (nicht App Translocation) | `macos-universal.tar.gz` | Entpacken in den Ordner des Bundles; Prüfung von `CFBundleIdentifier` und Version in `Info.plist`; Bundle umbenennen und austauschen; bei Fehler bleibt das alte |
| Windows: `uninstall.exe` neben dem Programm (NSIS) | `windows-x64-setup.exe` | Setup mit `/P /R /UPDATE` (passiv, danach Neustart), wie `tauri-plugin-updater` |
| Linux AppImage: `APPIMAGE` gesetzt | `linux-x86_64.AppImage` | Kopie neben die Datei, `0755`, umbenennen |
| Linux tar.gz: Programm ist `~/.local/bin/secure-mail-client` | `linux-x86_64.tar.gz` | Entpacken und `install.sh` des Archivs ausführen |
| Linux .deb: Programm ist `/usr/bin/secure-mail-client` | `linux-amd64.deb` | nur laden; braucht root, daher „Paket öffnen“ mit dem Paketinstaller |
| sonst, Entwicklungsbuild, Version `0.0.0` | – | keine Suche |

## Variantenvergleich

| | `tauri-plugin-updater` | eigenes Modul (umgesetzt) |
| --- | --- | --- |
| Voraussetzung | signierte Releases: Minisign-Schlüssel als Release-Secret, `latest.json`, `.sig`-Dateien, Umbau von `release.yml` | keine; passt zu den unsignierten Prerelease-Builds |
| Integrität | Signatur, schützt auch gegen einen veränderten Release | SHA-256, schützt gegen beschädigte oder unterwegs veränderte Dateien, nicht gegen einen veränderten Release |
| Aufwand | mittel, plus Schlüsselverwaltung durch den Inhaber | mittel, Installation je Plattform selbst |
| Abhängigkeiten | neues Plugin samt Abhängigkeiten | keine neuen (reqwest, sha2, serde vorhanden; `tar` des Systems) |
| Risiko | die KI darf keine Signierschlüssel verwenden (AGENTS.md Abschn. 5) | schwächere Prüfung als Signatur |

**Empfehlung:** Bis zum Pilot das eigene Modul. Ab Pilot sind signierte Updates Pflicht (AGENTS.md Abschn. 11). Dann wird die Prüfung um eine Signatur mit Schlüssel des Inhabers ergänzt, im Plugin oder als Minisign-Prüfung in `mailkern::update`. Ab dann gilt: ohne gültige Signatur keine Installation.

## Einstellung

`aktualisierung.json` im Konfigurationsordner der App, außerhalb des Tresors. Sie enthält nur `checkOnStart` (Standard `true`) und keine Maildaten.

## Umzug nach h2-invent-smc (#188)

Seit 2026-12-21 liegen Code und Releases unter `h2-invent-smc/secure-mail-client`. Der
App-Bezeichner heißt `io.github.h2-invent-smc.securemailclient` (vorher
`io.github.asdlfkjiueriuz32874.securemailclient`).

- **Einmal manuell installieren:** Ältere Versionen prüfen jede Download-Adresse gegen den alten
  Repo-Namen und laden das neue Release deshalb nicht automatisch.
- **Daten bleiben erhalten:** Beim ersten Start zieht die App ihre Ordner (Konfiguration, Tresor,
  lokale Daten, Cache) vom alten in den neuen Bezeichner um, bevor sie etwas anlegt. Vorhandenes
  wird nie überschrieben. Läuft die alte Version noch und hält Dateien offen, nutzt die App für
  diesen Start den alten Ordner und versucht es beim nächsten Start erneut.
- **macOS:** Mitteilungsrecht und „Standard-Mail-App“ hängen am Bezeichner und sind nach dem
  Umzug gegebenenfalls neu zu setzen.
