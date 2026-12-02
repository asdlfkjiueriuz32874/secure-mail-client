# Arbeitsregeln für KI-Assistenten

Diese Regeln gelten für jede KI, die in diesem Repository Code schreibt oder ändert. Grundlage ist das Konzept „Secure Mailclient“, Fassung 2.0. Bei Widerspruch zwischen Konzept und Code gilt das Konzept; Abweichungen werden im Pull Request offen benannt.

## 1. Arbeitsweise

1. Nie direkt auf `main` pushen. Jede Änderung kommt über einen eigenen Branch und einen Pull Request.
2. Nie selbst mergen und keine Pull Requests freigeben. Der Inhaber prüft und merged.
3. Kein Force-Push auf fremde oder geschützte Branches.
4. Ein Pull Request = ein Thema. Beschreibung auf Deutsch: was, warum, wie getestet, offene Punkte.
5. CI muss grün sein. Fehlschläge werden behoben, nicht abgeschaltet oder übersprungen.
6. Unklare oder sicherheitsrelevante Entscheidungen werden als Frage im Pull Request gestellt, nicht still entschieden.

## 2. Daten und Geheimnisse

1. Nur synthetische Testdaten: Domains `example.org`, `example.com` oder `.test`, erfundene Namen, erzeugte Schlüssel.
2. Keine echten Mails, Adressen, Passwörter, Tokens oder privaten Schlüssel im Repository, in Tests, Logs oder Issues.
3. Geheimnisse gehören nie in den Code. Gitleaks prüft jeden Push.
4. Logs enthalten nie Passwörter, Schlüssel, Mailinhalte, Betreffzeilen oder Adressen.

## 3. Sicherheitsvorgaben (verbindlich)

| Bereich | Vorgabe |
| --- | --- |
| Tresor | Zufälliger 256-Bit-Datenschlüssel, verschlüsselt mit einem Argon2id-Schlüssel (64 MiB, t=3, p=4, 128-Bit-Salt, RFC 9106 Abschn. 4) |
| Datenbank | SQLCipher (AES-256); Mails, Anhänge, Termine, Kontakte, Suchindex, PGP-Schlüssel nur dort oder einzeln verschlüsselt |
| Speicher | Schlüssel nur im RAM, nach Gebrauch mit `zeroize` löschen |
| Sperre | Manuell, nach 15 min Inaktivität (einstellbar), bei Systemsperre; laufende Operationen enden sauber, ohne Klartext zu hinterlassen |
| Platte | Keine temporären Klartextdateien, kein Eintrag in Spotlight oder Windows-Suche; Anhänge nur auf ausdrückliche Anweisung entschlüsselt speichern |
| Zugangsdaten | Im Schlüsselbund des Systems, nicht in der Datenbank |
| Transport | Nur TLS; TLS 1.3 bevorzugt; STARTTLS vor der Anmeldung Pflicht; ungültige Zertifikate brechen ab; für Tests eine eigene Test-CA statt Ausnahmen |
| Anzeige | Standard reiner Text; HTML nur auf Wunsch in isolierter Ansicht ohne App-Rechte; externe Inhalte blockiert |
| Statusanzeigen | PGP- und Sicherheitsstatus außerhalb des Mailinhalts zeichnen |
| OpenPGP | Alle Empfänger inkl. Bcc prüfen; widerrufene Schlüssel blockieren; neutraler Betreff bis Header-Schutz (RFC 9580, 9787, 9788); Server-Entwürfe nur für den eigenen Schlüssel verschlüsseln |
| Senden | SMTP-Annahme und Gesendet-Ablage getrennt behandeln; bei unklarer Annahme kein automatisches Neusenden |
| DAV | Schreiben mit `If-Match`; bei Konflikt beide Fassungen sichtbar |
| Benachrichtigungen | Entsperrt: Absender und Betreff (abschaltbar); gesperrt: nur Anzahl |
| Anhänge | Kein Virenscanner; Öffnen nur nach Bestätigung |

Keine eigene Kryptografie. Nur etablierte, geprüfte Bibliotheken.

## 4. Tests

1. Jede sicherheitsrelevante Funktion bekommt Negativtests, nicht nur Erfolgsfälle. Mindestens:
   - falsches Passwort wird abgelehnt und gibt keinen Schlüssel frei,
   - Sperre während einer laufenden Operation hinterlässt keinen Klartext und keine halben Daten,
   - nach jedem Testlauf liegen keine Klartextdateien auf der Platte.
2. Tests laufen auf Linux, macOS und Windows in der CI.
3. Tests, die fehlschlagen, werden nicht gelöscht oder auf `ignore` gesetzt, ohne das im Pull Request zu begründen.

## 5. Abhängigkeiten und CI

1. Neue Crates oder npm-Pakete im Pull Request begründen. `Cargo.lock` und `package-lock.json` werden eingecheckt.
2. GitHub Actions werden an vollständige Commit-SHAs gebunden, mit Versionskommentar.
3. Workflows bekommen nur die Rechte, die sie brauchen (`permissions:` explizit).
4. Sicherheitsprüfungen (CodeQL, `cargo audit`, `npm audit`, Gitleaks) werden nicht abgeschwächt.

## 6. Sprache

- Oberfläche, Dokumentation und Pull Requests: Deutsch.
- Bezeichner im Code: Englisch. Kommentare: Deutsch oder Englisch, einheitlich je Datei.

## 7. Noch nicht umgesetzt (ab Pilot)

Signierte Installer, SBOM und Herkunftsnachweis.
