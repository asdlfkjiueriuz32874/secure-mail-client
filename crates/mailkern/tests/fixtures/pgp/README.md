# Synthetische OpenPGP-Testschlüssel

Nur **öffentliche** Schlüssel, erzeugt mit GnuPG 2.4.4 in einem leeren Wegwerf-Schlüsselbund. Alle Adressen liegen unter `example.org`. Private Testschlüssel werden in den Tests bei jedem Lauf neu erzeugt und nie gespeichert.

| Datei | Eigenschaft | Erwartung |
| --- | --- | --- |
| `gpg-kontakt.asc` | Ed25519 + Curve25519, gültig | nutzbar |
| `rsa3072.asc` | RSA 3072, gültig | nutzbar |
| `nur-signieren.asc` | ohne Verschlüsselungsunterschlüssel | nur Signaturprüfung |
| `widerrufen.asc` | Hauptschlüssel widerrufen | gesperrt |
| `abgelaufen.asc` | 2020 erzeugt, 1 Tag gültig | gesperrt |
| `rsa1024.asc` | RSA 1024 | zu schwach |
| `sha1.asc` | Selbstsignaturen mit SHA-1 | nicht nutzbar |

Erzeugt mit `gpg --quick-gen-key` / `--quick-add-key` (für `abgelaufen.asc` mit `--faked-system-time 20200101T000000`, für `sha1.asc` mit `--cert-digest-algo SHA1`); der Widerruf stammt aus dem automatisch erzeugten Widerrufszertifikat.
