<p align="center"><img src="docs/bilder/header.png" alt="Secure Mailclient: E-Mail, Kalender und Kontakte für macOS, Windows und Linux, auf dem Gerät nichts im Klartext" width="100%"></p>

# Secure Mailclient

Ein Desktop-Client für macOS, Windows und Linux für E-Mail (IMAP/SMTP), Kalender (CalDAV) und Kontakte (CardDAV). Alle Daten liegen auf dem Gerät ausschließlich verschlüsselt.

> **Status:** frühe Entwicklung (Stufe 1, Prototyp). Nicht für echte Daten verwenden.

Alle Bilder zeigen die App mit synthetischen Beispieldaten (Adressen unter `example.org`, `example.com`, `example.net`).

## Funktionen im Überblick

### Mail: alle Konten in einer Ansicht

![Gemeinsamer Posteingang mit zwei Konten, geöffnete verschlüsselte und signierte Nachricht](docs/bilder/posteingang-hell.png)

- **Gemeinsamer Posteingang** mit Kontofarben und Filter je Konto, Favoriten, Labels und markierten Nachrichten.
- **Verschlüsselte Nachrichten** zeigen in der Liste nie eine Vorschau. Geöffnet stehen Verschlüsselung und Signatur als Status außerhalb des Inhalts („Verschlüsselt (OpenPGP). Betreff geschützt.“, „Gültig signiert von …“).
- **Drei Spalten** wie gewohnt: Ordner, Liste, Lesebereich. Liste verstellbar, Lesebereich einklappbar, alles per Tastatur bedienbar.

### HTML nur abgeschottet, Links erst nach Bestätigung

![HTML-Ansicht im abgeschotteten Rahmen, darüber die Linkliste mit Bestätigung](docs/bilder/html-ansicht.png)

Standard ist reiner Text. Die HTML-Fassung wählst du je Nachricht. Der Kern bereinigt sie und zeigt sie in einem Rahmen ohne Skripte, Formulare und Netzzugriff. Fremde Bilder lädt er nur auf Wunsch. Links sind im Inhalt nicht anklickbar: Ihre Ziele stehen nummeriert darüber und öffnen sich erst nach Bestätigung im Systembrowser.

### Schreiben mit OpenPGP

![Antwort auf eine verschlüsselte Nachricht: Empfänger als Chips, Status „Verschlüsselt“, Schlüssel der Empfänger](docs/bilder/verfassen.png)

- **Automatisch verschlüsseln**, wenn alle Empfänger (auch Bcc) einen gültigen Schlüssel haben. Der Status steht neben dem Betreff, die Schlüssel der Empfänger unter dem Text.
- **Antworten auf verschlüsselte Nachrichten** gehen nur verschlüsselt hinaus.
- **Empfänger als Chips**, per Ziehen oder Menü zwischen An, Cc und Bcc verschiebbar. Absender und Alias wählbar, HTML-Editor oder „Nur Text“, Anhänge per Systemdialog oder Ziehen.
- **Entwürfe** liegen im Tresor; Entwürfe aus dem Entwurfsordner des Servers lassen sich ebenfalls bearbeiten.

### Ordnen per Kontextmenü und Ziehen

![Kontextmenü einer Nachricht mit Untermenü „In Ordner verschieben“](docs/bilder/kontextmenue.png)

Rechtsklick, Kontextmenü-Taste oder Umschalt+F10: gelesen/ungelesen, markieren, in einen Ordner verschieben, löschen, auch für eine Mehrfachauswahl. Nachrichten lassen sich außerdem auf einen Ordner der Seitenleiste ziehen. Regeln sortieren neue Nachrichten automatisch.

### Kalender und Kontakte

<table>
<tr>
<td width="50%"><img src="docs/bilder/kalender.png" alt="Wochenansicht des Kalenders mit drei Kalendern"></td>
<td width="50%"><img src="docs/bilder/termin.png" alt="Termin mit Ort, Erinnerung und Teilnehmerstatus"></td>
</tr>
<tr>
<td colspan="2"><img src="docs/bilder/kontakte.png" alt="Kontaktliste und Kontakt mit OpenPGP-Schlüssel"></td>
</tr>
</table>

- **Eigene CalDAV/CardDAV-Konten**, unabhängig von den Mailkonten. Monats-, Wochen- und Tagesansicht, Farben je Kalender, Erinnerungen.
- **Ohne Verbindung** werden Änderungen im Tresor vorgemerkt und später gesendet. Änderungen vom Server werden je Feld zusammengeführt; nur echte Widersprüche zeigen beide Fassungen.
- **Einladungen** (`.ics`) zusagen, vorbehaltlich zusagen oder absagen; die Antwort geht nur an den Organisator.
- **Kontakte** mit OpenPGP-Schlüssel (vCard `KEY`), übernehmbar in den Schlüsselbund.

### Tresor, Sperre und Schlüssel

<table>
<tr>
<td width="50%"><img src="docs/bilder/entsperren.png" alt="Sperrbildschirm mit Master-Passwort und Hardware-Token"></td>
<td width="50%"><img src="docs/bilder/schluessel.png" alt="Einstellungen, Reiter Schlüssel: eigene Schlüssel je Konto und Schlüssel von Kontakten"></td>
</tr>
<tr>
<td width="50%"><img src="docs/bilder/einstellungen-sicherheit.png" alt="Einstellungen, Reiter Sicherheit"></td>
<td width="50%"><img src="docs/bilder/posteingang-dunkel.png" alt="Gemeinsamer Posteingang im dunklen Erscheinungsbild"></td>
</tr>
</table>

- **Entsperren** mit Master-Passwort oder zusätzlich mit FIDO2-Token (mit PIN).
- **Schlüssel** je Konto erzeugen, importieren, exportieren (privat nur mit Passphrase) und veröffentlichen; Autocrypt-Angebote werden erst nach Prüfung übernommen.
- **Hell und dunkel**, folgt auf Wunsch dem System.

## Grundsätze

- **Nichts im Klartext auf der Platte.** Mails, Termine, Kontakte, Suchindex und PGP-Schlüssel liegen in einer SQLCipher-Datenbank (AES-256).
- **Tresor mit Master-Passwort.** Ein zufälliger Datenschlüssel wird mit einem per Argon2id abgeleiteten Schlüssel verschlüsselt (64 MiB, 3 Durchläufe, 4 Bahnen, 128-Bit-Salt).
- **Automatische Sperre** nach 15 Minuten Inaktivität (einstellbar) und beim Sperren des Systems. Der Schlüssel wird dabei aus dem Speicher gelöscht.
- **Nur verschlüsselte Verbindungen** (TLS, STARTTLS vor der Anmeldung). Ungültige Zertifikate brechen ab.
- **OpenPGP** (PGP/MIME) für Nachrichten; widerrufene oder abgelaufene Schlüssel werden nicht verwendet.
- **Mail-Anzeige** standardmäßig als reiner Text; HTML nur auf Wunsch, bereinigt und abgeschottet (siehe oben).
- **Lokale Suche** über Betreff, Absender, Empfänger und Text, im Ordner, im Konto oder über alle Konten. Verschlüsselte Nachrichten sind nur über Absender und Empfänger auffindbar, außer du schaltest ihre Durchsuchbarkeit bewusst ein. Die Suche auf dem Server nennt vorher das Zielkonto.
- **Mitteilungen** bei neuen Mails (sofort per IMAP IDLE) und Terminerinnerungen; gesperrt nur mit Konto- bzw. Kalendername.
- **Relay (optional):** Alle Verbindungen können über einen eigenen [secure-mail-relay](https://github.com/h2-invent-smc/secure-mail-relay) laufen. Die TLS-Verbindung endet erst am Zielserver; der Relay sieht keine Inhalte. Er kann Konten verschlüsselt ausliefern und ein Remote-Wipe anweisen.
- **Sicherung** in einer separat verschlüsselten Datei mit eigenem Wiederherstellungsgeheimnis.
- **Oberfläche** nach den Vorgaben in `AGENTS.md` Abschnitt 12.

## Technik

| Baustein | Wahl |
| --- | --- |
| App-Rahmen | Tauri 2 |
| Kern | Rust |
| Oberfläche | Svelte mit TypeScript, Deutsch |
| Datenbank | SQLCipher über rusqlite |
| Schlüsselableitung | Argon2id |
| OpenPGP | Sequoia |
| HTML-Bereinigung | ammonia |

## Aufbau

```
crates/tresor/   Rust-Bibliothek: Schlüsselableitung, Datenbank, Sperrlogik
crates/mailkern/ Mail-, Kalender- und Kontaktkern: IMAP/SMTP, DAV, OpenPGP, Suche, Regeln, Relay
crates/testserver/  Nachgestellte Mail- und DAV-Server für Tests (eigene Test-CA je Lauf)
crates/hwtoken/  Hardware-Token (FIDO2 hmac-secret mit PIN) als Entsperr-Faktor; USB/HID bzw. Windows-WebAuthn-API
crates/systemsperre/  Erkennung der Systemsperre (Linux, macOS, Windows)
src-tauri/       Tauri-App (Rust)
src/             Oberfläche (Svelte, TypeScript)
```

## Bauen und testen

Voraussetzungen: Rust (stable), Node.js 22, unter Linux zusätzlich die [Tauri-Systempakete](https://v2.tauri.app/start/prerequisites/) und `libudev-dev` (FIDO2-Token über USB).

```sh
npm ci
npm run check          # TypeScript/Svelte prüfen
cargo test --workspace # Rust-Tests inkl. Negativtests
npm run tauri dev      # App starten
npm run tauri build    # Installer bauen (unsigniert)
```

## Testbuilds installieren

Die Builds sind unsigniert (Signatur erst ab Pilot). Download unter „Releases“ oder „Actions“ → Lauf → „Artifacts“.

- **macOS** (Intel und Apple Silicon): `Secure-Mailclient-macOS-universal.tar.gz` entpacken (Doppelklick), dann im Terminal die Quarantäne-Markierung entfernen und per Rechtsklick → „Öffnen“ starten:
  ```sh
  xattr -dr com.apple.quarantine "Secure Mailclient.app"
  ```
- **Windows:** `*-setup.exe` ausführen; SmartScreen warnt, „Weitere Informationen“ → „Trotzdem ausführen“.
- **Linux** – drei Wege:
  - **.deb (mit root):** `sudo apt install ./<datei>.deb`
  - **AppImage (ohne root):** `chmod +x Secure-Mailclient-*.AppImage`, dann starten. Fehlt FUSE (Meldung „dlopen(): error loading libfuse.so.2“), so starten: `./Secure-Mailclient-*.AppImage --appimage-extract-and-run`
  - **tar.gz (ohne root, mit Startmenü-Eintrag):** entpacken, dann `./install.sh` im entpackten Ordner. Installiert nach `~/.local/bin`, `~/.local/share/applications` und `~/.local/share/icons`. Erneutes Ausführen aktualisiert. Entfernen: `./install.sh --uninstall` (Einstellungen und Tresor bleiben).

  AppImage und tar.gz brauchen WebKitGTK 4.1 auf dem System (Debian/Ubuntu: `libwebkit2gtk-4.1-0`).

### Automatische Aktualisierung

Beim Start sucht die App einmal auf GitHub nach einem neueren Release, lädt die passende Datei im Hintergrund und prüft sie per SHA-256 gegen den Release-Text. Installiert wird beim nächsten Start (Einstellungen → Sicherheit → Aktualisierung: „Jetzt neu starten“ oder später). Abschaltbar unter Einstellungen → Sicherheit. macOS, Windows, AppImage und tar.gz installieren selbst; ein `.deb` braucht root und wird nur geladen („Paket öffnen“). Details und Variantenvergleich: [docs/aktualisierung.md](docs/aktualisierung.md).

### Hardware-Token (FIDO2)

Einstellungen → Sicherheit → Hardware-Token. Nötig: FIDO2-Token mit `hmac-secret` (z. B. Token2, YubiKey 5, Nitrokey 3) und eine auf dem Token gesetzte PIN. Das Master-Passwort bleibt immer gültig.

- **Linux:** Zugriff auf `/dev/hidraw*` für den angemeldeten Nutzer; die meisten Distributionen bringen passende udev-Regeln mit (systemd `60-fido-id.rules`, Paket `libfido2-1` bzw. `libu2f-udev`).
- **Windows:** über die Windows-WebAuthn-API, ohne Administratorrechte, ab Windows 11 22H2. Windows zeigt eigene Fenster für Token-Auswahl, PIN und Berührung.
- Derselbe Token funktioniert auf allen Systemen (Salt nach WebAuthn-PRF).

## Releases

Versionen vergibt der Workflow `release.yml` mit [H2-invent/action-compute-tag](https://github.com/H2-invent/action-compute-tag) (kein Upmerge):

- **Pull Request gegen `main`:** Vorschau-Version `<letzter Tag>-<run_id>` in der Zusammenfassung des Laufs; kein Tag, kein Release.
- **Merge nach `main`:** nächste Patch-Version (aus `release/X.Y`: `X.Y.0`). Gebaut werden `.deb`, AppImage, tar.gz, Windows-Setup und macOS-tar.gz; danach Tag `X.Y.Z` und GitHub-Release (Vorabversion, unsigniert) mit SHA-256-Prüfsummen.
- **Manuell** („Actions“ → „Release“ → „Run workflow“ auf `main`): Vorschau-Build aller Dateien als Artefakte, ohne Tag.

Die App-Version setzt der Build; `tauri.conf.json` bleibt `0.0.0`. Erster Tag: `0.1.0`.

## Mitarbeit

Änderungen laufen über Branches und Pull Requests; `main` ist geschützt. Regeln für KI-Assistenten stehen in [AGENTS.md](AGENTS.md).

## Lizenz

GPL-3.0, siehe [LICENSE](LICENSE).

## Bilder in dieser README

Die Bilder liegen in [`docs/bilder/`](docs/bilder/). Die Screenshots entstehen im Browser über die Oberfläche (`vite`) mit einem nachgestellten Rust-Kern und ausschließlich synthetischen Daten; sie zeigen keine echten Konten.
