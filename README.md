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
crates/systemsperre/  Erkennung der Systemsperre (Linux, macOS, Windows)
src-tauri/       Tauri-App (Rust)
src/             Oberfläche (Svelte, TypeScript)
```

## Bauen und testen

Voraussetzungen: Rust (stable), Node.js 22, unter Linux zusätzlich die [Tauri-Systempakete](https://v2.tauri.app/start/prerequisites/).

```sh
npm ci
npm run check          # TypeScript/Svelte prüfen
cargo test --workspace # Rust-Tests inkl. Negativtests
npm run tauri dev      # App starten
npm run tauri build    # Installer bauen (unsigniert)
```

## Testbuilds installieren

Die CI-Builds sind unsigniert (Signatur erst ab Pilot). Download unter „Actions“ → Lauf → „Artifacts“.

- **macOS** (Intel und Apple Silicon): `Secure-Mailclient-macOS-universal.tar.gz` entpacken (Doppelklick), dann im Terminal die Quarantäne-Markierung entfernen und per Rechtsklick → „Öffnen“ starten:
  ```sh
  xattr -dr com.apple.quarantine "Secure Mailclient.app"
  ```
- **Windows:** `*-setup.exe` ausführen; SmartScreen warnt, „Weitere Informationen“ → „Trotzdem ausführen“.
- **Linux:** `.deb` mit `sudo apt install ./<datei>.deb` installieren.

## Mitarbeit

Änderungen laufen über Branches und Pull Requests; `main` ist geschützt. Regeln für KI-Assistenten stehen in [AGENTS.md](AGENTS.md).

## Lizenz

GPL-3.0, siehe [LICENSE](LICENSE).
