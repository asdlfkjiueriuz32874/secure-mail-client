# TLS-Profil

Gilt für alle Serververbindungen (IMAP, SMTP, später DAV). Grundlage: Konzept Fassung 2.0, Kapitel 5; RFC 8314, RFC 9325, RFC 9525.

| Punkt | Festlegung |
| --- | --- |
| Bibliothek | rustls 0.23 mit Kryptoanbieter `ring` |
| Versionen | TLS 1.3 bevorzugt; TLS 1.2 zulässig; TLS 1.1 und älter nicht verfügbar |
| TLS-1.2-Suiten | nur rustls-Standard: ECDHE mit AES-GCM oder ChaCha20-Poly1305; Extended Master Secret; keine CBC-, RSA-Schlüsseltausch- oder Export-Suiten |
| Zertifikatsprüfung | Zertifikatsspeicher und Prüfung des Betriebssystems (`rustls-platform-verifier`); Dienstname muss zum konfigurierten Servernamen passen |
| Ausnahmen | keine; es gibt keine Option, die Prüfung abzuschalten |
| Sitzungswiederaufnahme | abgeschaltet (IMAP) |
| IMAP | IMAPS (993) bevorzugt; bei STARTTLS (143) wird vor TLS nur `STARTTLS` gesendet, die Klartextphase liest ohne Puffer; PREAUTH ohne TLS führt zum Abbruch |
| SMTP | SMTPS (465) bevorzugt; bei Submission (587) ist STARTTLS Pflicht, ohne STARTTLS keine Anmeldung |
| Tests | eigene Test-CA je Testlauf (`crates/testserver`), als einziger Vertrauensanker; Fehlerfälle: falscher Dienstname, unbekannte CA, fehlendes STARTTLS, eingeschleuste Daten nach STARTTLS |
