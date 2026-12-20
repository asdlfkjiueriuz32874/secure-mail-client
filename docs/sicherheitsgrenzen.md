# Sicherheitsgrenzen

Stand: 2026-12-20 (Issues #175–#184, Security-Reviews vom 2026-12-20). Hier steht, was der Client
schützt, was nicht und warum.

## Sperre und Sitzungen (#175, #178, #182, #183)

- Eine Sperre hat Vorrang vor einer laufenden Entsperrung. Jede Sperre erhöht im Tresor eine
  Sperrgeneration. Eine Entsperrung übernimmt ihre Datenbankverbindung nur, wenn seit ihrem Start
  nicht gesperrt wurde; sonst schließt sie die Verbindung wieder. Ruhezustand und Systemsperre
  während einer laufenden Entsperrung führen zur Sperre.
- Klartext, der außerhalb der Datenbank entsteht (Entschlüsselung, Antwort- und
  Weiterleitungsvorlagen, Anhänge), wird nur an dieselbe Sitzung zurückgegeben. Nach einer Sperre
  gilt eine alte Sitzung nie wieder, auch nicht nach erneutem Entsperren.
- Systemmeldungen mit Absender, Betreff oder Termintitel prüft der Kern unter dem
  Verbindungs-Mutex des Tresors (`Vault::while_session`). Eine Sperre kann nicht zwischen Prüfung
  und Anzeige fallen.
- Der Zugangsdaten-Zwischenspeicher ist an Entsperr-Epochen gebunden. Gesperrt liest er nicht aus
  dem Schlüsselbund. Einzige Ausnahme ist die gesperrte Mail-Benachrichtigung (AGENTS.md §8).

## Datenschlüssel und Kopfdatei (#176)

- Beim normalen Passwortwechsel ohne Erneuerung wird der Datenschlüssel (DEK) nur neu verpackt. Eine
  alte Kopie von `tresor.json` öffnet dann mit dem alten Passwort weiterhin die aktuelle Datenbank.
- „Datenschlüssel erneuern“ (beim Passwortwechsel und beim Entfernen eines Tokens standardmäßig an,
  zusätzlich unter Einstellungen → Sicherheit) erzeugt einen neuen DEK und verschlüsselt die
  Datenbank mit SQLCipher `PRAGMA rekey` neu. Dabei werden alle Hardware-Token entfernt. Danach
  öffnen alte Kopfdateien, alte Passwörter und frühere Token-Antworten die aktuelle Datenbank nicht
  mehr.
- Der Ablauf ist absturzsicher. Zuerst wird die nächste Kopfdatei als `tresor.json.rotation`
  geschrieben. Dann wird neu verschlüsselt (atomar), die Generation in der Datenbank gesetzt und die
  Datei umbenannt. Das nächste Entsperren mit dem Master-Passwort vollendet oder verwirft einen
  unterbrochenen Vorgang. Klartext entsteht dabei nicht.
- Kopfdatei Fassung 2: Generation und Faktor-Kennungen gehören zu den authentifizierten Daten. Eine
  Kopfdatei mit kleinerer Generation als die Datenbank wird abgelehnt.
- Grenze: Ältere vollständige Sicherungen des Tresor-Ordners öffnen weiterhin ihren damaligen Stand
  mit den damaligen Zugangsdaten. Gegen das Zurückspielen eines vollständigen alten Ordners hilft nur
  ein externer, vertrauenswürdiger Speicher, den es nicht gibt.

## Hardware-Token (#177)

- Der Token ist ein Besitzfaktor wie ein Schlüssel. Er ist keine Zwei-Faktor-Anmeldung, und das
  Master-Passwort bleibt immer gültig.
- Rollierende Challenge: Nach jedem Entsperren mit dem Token erzeugt der Tresor eine neue Challenge,
  lässt sie beantworten und verpackt den DEK damit neu. Dafür ist eine zweite Berührung nötig; unter
  Windows erscheint ein zweites Systemfenster.
  - Die Bibliothek `ctap-hid-fido2` fragt je Abfrage nur ein Salt ab, daher zwei Abfragen.
  - Eine früher aufgezeichnete Antwort öffnet die aktuelle Kopfdatei dann nicht mehr.
  - Scheitert die zweite Abfrage, bleibt die bisherige Challenge gültig.
- Grenze: Eine alte Kopie der Kopfdatei zusammen mit der damaligen Antwort öffnet die Datenbank,
  solange der DEK nicht erneuert wurde. Bei Verlust oder Verdacht deshalb „Datenschlüssel
  erneuern“.

## Argon2-Grenzen (#180)

Werte aus Kopfdateien und Sicherungen werden vor jeder Speicherreservierung geprüft.

| Wert | Untergrenze | Obergrenze |
| --- | --- | --- |
| Speicher | 64 MiB | 1 GiB |
| Durchläufe t | 3 | 12 |
| Parallelität p | 1 | 16 |
| Speicher × Durchläufe | – | 3 GiB (16-fache Vorgabe) |

Vorgabe für neue Tresore unverändert: 64 MiB, t = 3, p = 4. Die Ableitung läuft nie im UI-Thread.

Messung (Release-Build, 2 Kerne Intel Xeon 2,3 GHz, Testumgebung,
`cargo test -p tresor --release --test kdf_grenzen180 -- --ignored --nocapture`):

| Parameter | Dauer |
| --- | --- |
| Vorgabe 64 MiB, t = 3, p = 4 | 0,14 s |
| 1 GiB, t = 3, p = 4 (Grenze Speicher) | 3,17 s |
| 256 MiB, t = 12, p = 4 (Grenze Aufwand) | 2,46 s |

Offen vor dem Pilot: dieselbe Messung auf den schwächsten Zielgeräten. Die Obergrenzen werden danach
bestätigt oder gesenkt.

`PRAGMA cipher_memory_security = ON` wird vor dem ersten `PRAGMA key` gesetzt und geprüft (Wert 1),
sonst öffnet der Tresor nicht. Laut SQLCipher gilt die Einstellung für den ganzen Prozess und muss
früh gesetzt werden.

## Klartextgrenzen (#181)

- Private OpenPGP-Schlüssel liegen nach dem Import ohne eigene Passphrase in der SQLCipher-Datenbank.
  Wer die entsperrte Datenbank kontrolliert, kann sie verwenden. Der Export verschlüsselt private
  Teile wieder mit einer Passphrase.
- `sperr-hinweise.json` (AGENTS.md §8) und im Standardprogramm geöffnete Anhänge (Ordner
  `geoeffnet`, wird bei Sperre, Beenden und Start geleert) liegen außerhalb des Tresors.
- Exporte (#179): Die Zieldatei wird ohne Folgen eines symbolischen Links geöffnet (`O_NOFOLLOW`
  bzw. `FILE_FLAG_OPEN_REPARSE_POINT`). Art, harte Links und Rechte werden am Deskriptor geprüft;
  unter Unix ist sie 0600 vor dem Schreiben, auch bei vorhandener Datei. Nach einer Sperre während
  des Schreibens wird die Datei entfernt. Grenze: Symbolische Links in übergeordneten Ordnern werden
  gefolgt; den Ordner wählt der Nutzer selbst.

## Zurücksetzen (#181)

„Master-Passwort vergessen“ löscht Kopfdatei, Datenbank und Begleitdateien (WAL, SHM, Journal,
Zwischenstände). Sicheres Überschreiben ist nicht garantiert. Auf SSDs (Wear-Leveling) und
Dateisystemen, die beim Schreiben kopieren (APFS, Btrfs, ZFS), können verschlüsselte Reste bleiben.
Diese lassen sich mit dem bisherigen Master-Passwort unter Umständen noch öffnen. Empfehlung:
Festplattenverschlüsselung des Systems (FileVault, BitLocker, LUKS) und geschützter Gerätezugang.

## Relay (#184, Relay #28/#29)

- Vertrauensmodell (F-01, Entscheidung 2026-12-20): `smc-config.v4` schützt gespeicherte Configs
  gegen passive Leser der Relay-Festplatte. Ein aktiv betriebener Relay oder ein TLS-Endpunkt, der den
  Client-Verkehr terminiert, sieht das Bearer-Token. Er kann Configs entschlüsseln, ersetzen und
  Wipe-Anweisungen versiegeln; er ist voll vertrauenswürdig.
- Der Client nimmt vom Relay nur `smc-config.v4` an; Klartext (v1/v2/v3) lehnt er ab.
- Remote-Wipe:
  - nur versiegelt, mit Einmal-Kennung, je Kennung höchstens einmal (Protokoll
    `fernloeschung.json`);
  - den Umfang legt allein der Relay fest; die App führt ihn vollständig aus, eine lokale
    Begrenzung gibt es nicht (Entscheidung 2026-12-20, #186);
  - „vollständig gelöscht“ wird nur bei Erfolg gemeldet.
