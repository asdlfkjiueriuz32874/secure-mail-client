//! Negativtests für den Tresor. Nur synthetische Daten.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::Duration;

use tresor::header::{HEADER_FILE, Header};
use tresor::{DB_FILE, Error, KdfParams, Vault};

/// Test-Passwörter werden je Lauf zufällig erzeugt: keine festen
/// Geheimnisse im Code.
fn zufall(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).unwrap();
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

static PASSWORT: LazyLock<String> = LazyLock::new(|| zufall(16));
const KANARIE: &str = "SYNTHETISCH-KANARIE-7f3a9c-nur-test@example.org";

fn neuer_tresor() -> (tempfile::TempDir, Vault) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tresor");
    let v = Vault::create(&dir, &PASSWORT, KdfParams::RECOMMENDED).unwrap();
    (tmp, v)
}

fn tabelle_anlegen(v: &Vault) {
    v.with_conn(|c, _| {
        c.execute_batch("CREATE TABLE notiz (id INTEGER PRIMARY KEY, text TEXT NOT NULL);")?;
        Ok(())
    })
    .unwrap();
}

fn anzahl_notizen(v: &Vault) -> i64 {
    v.with_conn(|c, _| Ok(c.query_row("SELECT count(*) FROM notiz", [], |r| r.get(0))?))
        .unwrap()
}

// ---------------------------------------------------------------- Passwort

#[test]
fn falsches_passwort_wird_abgelehnt() {
    let (_tmp, v) = neuer_tresor();
    v.lock();

    let mut fast_gleich = PASSWORT.clone();
    let letztes = fast_gleich.pop().unwrap();
    fast_gleich.push(if letztes == '0' { '1' } else { '0' });
    for falsch in [
        String::new(),
        zufall(3),
        zufall(16),
        fast_gleich,
        format!("{} ", *PASSWORT),
        PASSWORT.to_uppercase(),
    ] {
        assert!(
            matches!(v.unlock(&falsch), Err(Error::WrongPassword)),
            "Passwort {falsch:?} darf nicht entsperren"
        );
        assert!(!v.is_unlocked());
        assert!(matches!(v.with_conn(|_, _| Ok(())), Err(Error::Locked)));
    }

    v.unlock(&PASSWORT).unwrap();
    assert!(v.is_unlocked());
}

#[test]
fn falsches_passwort_auch_nach_neuem_oeffnen() {
    let (tmp, v) = neuer_tresor();
    let dir = v.dir().to_owned();
    drop(v);
    let v = Vault::open(&dir).unwrap();
    assert!(!v.is_unlocked());
    assert!(matches!(v.unlock(&zufall(16)), Err(Error::WrongPassword)));
    assert!(!v.is_unlocked());
    drop(tmp);
}

#[test]
fn schwaches_passwort_beim_anlegen_abgelehnt() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("tresor");
    assert!(matches!(
        Vault::create(&dir, &zufall(2), KdfParams::RECOMMENDED),
        Err(Error::WeakPassword(_))
    ));
    assert!(!Vault::exists(&dir));
}

#[test]
fn vorhandener_tresor_wird_nicht_ueberschrieben() {
    let (_tmp, v) = neuer_tresor();
    assert!(matches!(
        Vault::create(v.dir(), &PASSWORT, KdfParams::RECOMMENDED),
        Err(Error::AlreadyExists)
    ));
}

#[test]
fn passwort_aendern() {
    let (_tmp, v) = neuer_tresor();
    tabelle_anlegen(&v);
    v.with_conn(|c, _| {
        c.execute("INSERT INTO notiz(text) VALUES ('a')", [])?;
        Ok(())
    })
    .unwrap();

    let neu = zufall(16);
    assert!(matches!(
        v.change_password(&zufall(16), &neu),
        Err(Error::WrongPassword)
    ));
    v.change_password(&PASSWORT, &neu).unwrap();
    v.lock();

    assert!(matches!(v.unlock(&PASSWORT), Err(Error::WrongPassword)));
    v.unlock(&neu).unwrap();
    assert_eq!(anzahl_notizen(&v), 1);
}

#[test]
fn passwort_aendern_nur_entsperrt() {
    let (_tmp, v) = neuer_tresor();
    v.lock();
    assert!(matches!(
        v.change_password(&PASSWORT, &zufall(16)),
        Err(Error::Locked)
    ));
}

// ------------------------------------------------------------- Kopfdatei

#[test]
fn kopfdatei_nutzt_vorgegebene_argon2_parameter() {
    let (_tmp, v) = neuer_tresor();
    let h = Header::load(v.dir()).unwrap();
    assert_eq!(h.kdf.memory_kib, 64 * 1024);
    assert_eq!(h.kdf.iterations, 3);
    assert_eq!(h.kdf.parallelism, 4);
    assert_eq!(h.salt.len(), 32, "Salt muss 128 Bit haben");
}

#[test]
fn salt_ist_je_tresor_verschieden() {
    let (_a, va) = neuer_tresor();
    let (_b, vb) = neuer_tresor();
    let ha = Header::load(va.dir()).unwrap();
    let hb = Header::load(vb.dir()).unwrap();
    assert_ne!(ha.salt, hb.salt);
    assert_ne!(ha.wrapped_key, hb.wrapped_key);
}

fn kopf_aendern(dir: &Path, f: impl FnOnce(&mut serde_json::Value)) {
    let p = dir.join(HEADER_FILE);
    let mut j: serde_json::Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    f(&mut j);
    fs::write(&p, serde_json::to_vec(&j).unwrap()).unwrap();
}

#[test]
fn abgeschwaechte_parameter_werden_abgelehnt() {
    let (_tmp, v) = neuer_tresor();
    v.lock();
    kopf_aendern(v.dir(), |j| j["kdf"]["memory_kib"] = 1024.into());
    assert!(matches!(v.unlock(&PASSWORT), Err(Error::CorruptHeader)));
    assert!(!v.is_unlocked());
}

#[test]
fn veraendertes_salt_wird_erkannt() {
    let (_tmp, v) = neuer_tresor();
    v.lock();
    kopf_aendern(v.dir(), |j| {
        j["salt"] = "00000000000000000000000000000000".into()
    });
    assert!(matches!(v.unlock(&PASSWORT), Err(Error::WrongPassword)));
}

#[test]
fn veraenderter_schluessel_wird_erkannt() {
    let (_tmp, v) = neuer_tresor();
    v.lock();
    kopf_aendern(v.dir(), |j| {
        let mut s = j["wrapped_key"].as_str().unwrap().to_owned();
        let last = if s.ends_with('0') { '1' } else { '0' };
        s.pop();
        s.push(last);
        j["wrapped_key"] = s.into();
    });
    assert!(matches!(v.unlock(&PASSWORT), Err(Error::WrongPassword)));
}

#[test]
fn fremde_datenbank_wird_nicht_geoeffnet() {
    let (_a, va) = neuer_tresor();
    let (_b, vb) = neuer_tresor();
    va.lock();
    vb.lock();
    fs::copy(va.dir().join(DB_FILE), vb.dir().join(DB_FILE)).unwrap();
    assert!(vb.unlock(&PASSWORT).is_err());
    assert!(!vb.is_unlocked());
}

// ----------------------------------------------------------------- Sperre

#[test]
fn sperre_waehrend_laufender_operation() {
    let (_tmp, v) = neuer_tresor();
    let v = Arc::new(v);
    tabelle_anlegen(&v);

    let (gestartet_tx, gestartet_rx) = mpsc::channel();
    let v2 = Arc::clone(&v);
    let op = thread::spawn(move || {
        v2.with_conn(|c, guard| {
            let tx = c.transaction()?;
            for i in 0..100_000 {
                guard.check()?;
                tx.execute(
                    "INSERT INTO notiz(text) VALUES (?1)",
                    [format!("{KANARIE}-{i}")],
                )?;
                if i == 10 {
                    gestartet_tx.send(()).unwrap();
                }
                thread::sleep(Duration::from_millis(1));
            }
            tx.commit()?;
            Ok(())
        })
    });

    gestartet_rx.recv().unwrap();
    v.lock(); // wartet, bis die Operation abgebrochen ist

    let ergebnis = op.join().unwrap();
    assert!(
        matches!(ergebnis, Err(Error::Locked)),
        "laufende Operation muss mit Locked enden, war {ergebnis:?}"
    );
    assert!(!v.is_unlocked());
    assert!(matches!(v.with_conn(|_, _| Ok(())), Err(Error::Locked)));

    // Keine halben Daten: Transaktion wurde zurückgerollt.
    keine_klartext_spuren(v.dir());
    v.unlock(&PASSWORT).unwrap();
    assert_eq!(anzahl_notizen(&v), 0);
}

#[test]
fn sperre_ohne_mitwirkung_der_operation_wartet() {
    // Eine kurze Operation ohne `check` läuft zu Ende; die Sperre wartet.
    let (_tmp, v) = neuer_tresor();
    let v = Arc::new(v);
    tabelle_anlegen(&v);

    let (tx, rx) = mpsc::channel();
    let v2 = Arc::clone(&v);
    let op = thread::spawn(move || {
        v2.with_conn(|c, _| {
            tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(200));
            c.execute("INSERT INTO notiz(text) VALUES ('fertig')", [])?;
            Ok(())
        })
    });
    rx.recv().unwrap();
    v.lock();
    assert!(!v.is_unlocked());
    op.join().unwrap().unwrap();

    v.unlock(&PASSWORT).unwrap();
    assert_eq!(anzahl_notizen(&v), 1);
}

#[test]
fn ergebnis_aus_alter_sitzung_wird_verworfen() {
    // Ein Auftrag (z. B. Netzwerk oder Prüfung) merkt sich seine Sitzung.
    let (_tmp, v) = neuer_tresor();
    let alt = v.with_conn(|_, g| Ok(g.session())).unwrap();
    assert!(v.is_current_session(alt));

    v.lock();
    assert!(
        !v.is_current_session(alt),
        "gesperrt: kein Ergebnis übernehmen"
    );
    assert_eq!(v.current_session(), None);

    v.unlock(&PASSWORT).unwrap();
    assert!(
        !v.is_current_session(alt),
        "nach erneutem Entsperren gilt das alte Ergebnis nicht"
    );
    let neu = v.current_session().unwrap();
    assert_ne!(neu, alt);
    assert!(v.is_current_session(neu));
}

#[test]
fn volltextsuche_fts5_verfuegbar_und_verschluesselt() {
    let (tmp, v) = neuer_tresor();
    v.with_conn(|c, _| {
        c.execute_batch("CREATE VIRTUAL TABLE suche USING fts5(betreff, text);")?;
        c.execute(
            "INSERT INTO suche(betreff, text) VALUES ('Testbetreff', ?1)",
            [KANARIE],
        )?;
        let treffer: i64 = c.query_row(
            "SELECT count(*) FROM suche WHERE suche MATCH 'Testbetreff'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(treffer, 1);
        Ok(())
    })
    .unwrap();
    keine_klartext_spuren(tmp.path());
    v.lock();
    keine_klartext_spuren(tmp.path());
}

#[test]
fn nach_sperre_keine_neuen_operationen() {
    let (_tmp, v) = neuer_tresor();
    v.lock();
    assert!(matches!(v.with_conn(|_, _| Ok(())), Err(Error::Locked)));
    assert!(matches!(v.auto_lock_minutes(), Err(Error::Locked)));
    assert!(matches!(v.set_auto_lock_minutes(5), Err(Error::Locked)));
}

#[test]
fn sperrzeit_standard_und_einstellbar() {
    let (_tmp, v) = neuer_tresor();
    assert_eq!(v.auto_lock_minutes().unwrap(), 15);
    v.set_auto_lock_minutes(30).unwrap();
    assert!(matches!(
        v.set_auto_lock_minutes(0),
        Err(Error::InvalidValue(_))
    ));
    assert!(matches!(
        v.set_auto_lock_minutes(1441),
        Err(Error::InvalidValue(_))
    ));
    v.lock();
    v.unlock(&PASSWORT).unwrap();
    assert_eq!(v.auto_lock_minutes().unwrap(), 30);
}

// ------------------------------------------------------- Keine Klartexte

/// Durchsucht alle Dateien unter `dir` nach Klartext-Spuren.
fn keine_klartext_spuren(dir: &Path) {
    let utf16: Vec<u8> = KANARIE.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let muster: [&[u8]; 4] = [
        KANARIE.as_bytes(),
        &utf16,
        PASSWORT.as_bytes(),
        b"SQLite format 3\0",
    ];
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let inhalt = fs::read(&p).unwrap();
            for m in muster {
                assert!(
                    !inhalt.windows(m.len()).any(|w| w == m),
                    "Klartext gefunden in {}",
                    p.display()
                );
            }
        }
    }
}

fn kanarien_schreiben(v: &Vault) {
    tabelle_anlegen(v);
    v.with_conn(|c, _| {
        let tx = c.transaction()?;
        for i in 0..500 {
            tx.execute(
                "INSERT INTO notiz(text) VALUES (?1)",
                [format!("{KANARIE}-{i}")],
            )?;
        }
        tx.commit()?;
        // Auch gelöschte Daten dürfen nicht im Klartext stehen bleiben.
        c.execute("DELETE FROM notiz WHERE id % 2 = 0", [])?;
        c.execute_batch("CREATE INDEX notiz_text ON notiz(text);")?;
        Ok(())
    })
    .unwrap();
}

#[test]
fn keine_klartextdateien_auf_der_platte() {
    let (tmp, v) = neuer_tresor();
    kanarien_schreiben(&v);

    // Entsperrt: auch dann darf nichts im Klartext liegen.
    keine_klartext_spuren(tmp.path());

    v.lock();
    keine_klartext_spuren(tmp.path());

    // Nur die erwarteten Dateien: Datenbank, Kopfdatei und die leeren
    // Markierungen für den Ausschluss aus der Systemsuche (Etappe 16).
    let mut namen: Vec<String> = fs::read_dir(v.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    namen.sort();
    let markierungen = [".metadata_never_index", ".nomedia", ".trackerignore"];
    let mut erwartet: Vec<String> = markierungen.iter().map(|m| m.to_string()).collect();
    erwartet.extend([DB_FILE.to_owned(), HEADER_FILE.to_owned()]);
    assert_eq!(namen, erwartet);
    for m in markierungen {
        assert_eq!(
            fs::metadata(v.dir().join(m)).unwrap().len(),
            0,
            "{m} ist leer"
        );
    }

    // Daten sind nach dem Entsperren wieder da.
    v.unlock(&PASSWORT).unwrap();
    assert_eq!(anzahl_notizen(&v), 250);
}

#[test]
fn keine_klartextdateien_nach_abbruch_ohne_sperre() {
    // Prozessende ohne `lock` (Drop) hinterlässt ebenfalls keinen Klartext.
    let (tmp, v) = neuer_tresor();
    kanarien_schreiben(&v);
    drop(v);
    keine_klartext_spuren(tmp.path());
}

#[cfg(unix)]
#[test]
fn dateirechte_nur_fuer_eigenen_benutzer() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, v) = neuer_tresor();
    let modus = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(modus(v.dir()), 0o700);
    assert_eq!(modus(&v.dir().join(DB_FILE)), 0o600);
    assert_eq!(modus(&v.dir().join(HEADER_FILE)), 0o600);
}

// ------------------------------------------------ Passwort vergessen

#[test]
fn zuruecksetzen_loescht_nur_tresordateien() {
    let (tmp, v) = neuer_tresor();
    tabelle_anlegen(&v);
    let dir = v.dir().to_owned();
    // Fremde Datei im selben Ordner bleibt unberührt.
    fs::write(dir.join("fremd.txt"), b"x").unwrap();
    v.lock();
    drop(v);
    Vault::reset(&dir).unwrap();
    assert!(!Vault::exists(&dir));
    assert!(!dir.join(HEADER_FILE).exists());
    assert!(!dir.join(DB_FILE).exists());
    assert!(dir.join("fremd.txt").exists());
    assert!(matches!(
        Vault::open(&dir),
        Err(Error::NotFound | Error::Io(_))
    ));
    // Wiederholbar und danach neu einrichtbar; alte Daten sind weg.
    Vault::reset(&dir).unwrap();
    let neu = Vault::create(&dir, &zufall(16), KdfParams::RECOMMENDED).unwrap();
    assert!(
        neu.with_conn(|c, _| Ok(
            c.query_row("SELECT count(*) FROM notiz", [], |r| r.get::<_, i64>(0))?
        ))
        .is_err(),
        "alte Tabelle existiert nicht mehr"
    );
    drop(tmp);
}

#[test]
fn tresor_von_systemsuche_ausgenommen() {
    let (_tmp, v) = neuer_tresor();
    for m in [".trackerignore", ".nomedia", ".metadata_never_index"] {
        assert!(v.dir().join(m).exists(), "{m} fehlt");
    }
    // Ältere Tresore: beim Öffnen nachgeholt.
    let dir = v.dir().to_owned();
    fs::remove_file(dir.join(".nomedia")).unwrap();
    drop(v);
    let _ = Vault::open(&dir).unwrap();
    assert!(dir.join(".nomedia").exists());
}
