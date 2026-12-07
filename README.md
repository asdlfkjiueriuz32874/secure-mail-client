# Secure Mailclient

Ein Desktop-Client für macOS, Windows und Linux für E-Mail (IMAP/SMTP), Kalender (CalDAV) und Kontakte (CardDAV). Alle Daten liegen auf dem Gerät ausschließlich verschlüsselt.

> **Status:** frühe Entwicklung (Stufe 1, Prototyp). Nicht für echte Daten verwenden.

## Grundsätze

- **Nichts im Klartext auf der Platte.** Mails, Termine, Kontakte, Suchindex und PGP-Schlüssel liegen in einer SQLCipher-Datenbank (AES-256).
- **Tresor mit Master-Passwort.** Ein zufälliger Datenschlüssel wird mit einem per Argon2id abgeleiteten Schlüssel verschlüsselt (64 MiB, 3 Durchläufe, 4 Bahnen, 128-Bit-Salt).
- **Automatische Sperre** nach 15 Minuten Inaktivität (einstellbar) und beim Sperren des Systems. Der Schlüssel wird dabei aus dem Speicher gelöscht.
- **Nur verschlüsselte Verbindungen** (TLS, STARTTLS vor der Anmeldung). Ungültige Zertifikate brechen ab.
- **OpenPGP** für Nachrichten.
- **Mail-Anzeige** als reiner Text; die HTML-Fassung steht vorerst nur als Anhang bereit.
- **Lokale Suche** über Betreff, Absender, Empfänger und Text, im Ordner, im Konto oder über alle Konten. Verschlüsselte Nachrichten sind nur über Absender und Empfänger auffindbar.
- **Kalender und Kontakte** über CalDAV/CardDAV mit eigenen Konten: Monats- und Wochenansicht, Kontaktliste, Anlegen und Bearbeiten. Abgleich im einstellbaren Takt, Änderungen ohne Verbindung werden vorgemerkt, Änderungen vom Server je Feld zusammengeführt; nur echte Widersprüche zeigen beide Fassungen.
- **Mitteilungen** bei neuen Mails (sofort per IMAP IDLE) und Terminerinnerungen; gesperrt nur mit Konto- bzw. Kalendername.
- **Oberfläche** in drei Spalten (Ordner, Liste, Lesebereich) mit hellem und dunklem Erscheinungsbild; Vorgaben in `AGENTS.md` Abschnitt 12.

## Technik

| Baustein | Wahl |
| --- | --- |
| App-Rahmen | Tauri 2 |
| Kern | Rust |
| Oberfläche | Svelte mit TypeScript, Deutsch |
| Datenbank | SQLCipher über rusqlite |
| Schlüsselableitung | Argon2id |

## Aufbau

```
crates/tresor/   Rust-Bibliothek: Schlüsselableitung, Datenbank, Sperrlogik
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
