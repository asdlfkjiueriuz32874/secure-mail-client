//! #175: Eine Sperre hat Vorrang vor einer noch laufenden Entsperrung.
//! Deterministisch über den Test-Haken (Feature `test-hooks`): die
//! Entsperrung hält nach der Schlüsselableitung bzw. Token-Antwort an, der
//! Test sperrt und lässt sie dann weiterlaufen. Nur synthetische Daten.

use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;

use hmac::{Hmac, Mac};
use sha1::Sha1;
use tresor::factor::{Factor, Kind};
use tresor::{DB_FILE, Error, KdfParams, Vault};

fn zufall(bytes: usize) -> Vec<u8> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).unwrap();
    buf
}

static PASSWORT: LazyLock<String> =
    LazyLock::new(|| zufall(16).iter().map(|x| format!("{x:02x}")).collect());

fn tresor() -> (tempfile::TempDir, Arc<Vault>) {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &PASSWORT, KdfParams::MINIMUM).unwrap();
    v.with_conn(|c, _| {
        Ok(c.execute_batch("CREATE TABLE x (a TEXT); INSERT INTO x VALUES ('da');")?)
    })
    .unwrap();
    v.lock();
    (tmp, Arc::new(v))
}

/// Haken, der meldet, dass die Entsperrung angehalten hat, und auf das
/// Weiter-Signal wartet.
struct Halt {
    erreicht: mpsc::Receiver<()>,
    weiter: mpsc::Sender<()>,
}

fn anhalten(v: &Vault) -> Halt {
    let (tx_erreicht, erreicht) = mpsc::channel();
    let (weiter, rx_weiter) = mpsc::channel::<()>();
    let rx_weiter = Mutex::new(rx_weiter);
    v.set_unlock_hook(Some(Arc::new(move || {
        tx_erreicht.send(()).unwrap();
        rx_weiter.lock().unwrap().recv().unwrap();
    })));
    Halt { erreicht, weiter }
}

fn wal_offen(v: &Vault) -> bool {
    v.dir().join(format!("{DB_FILE}-wal")).exists()
        || v.dir().join(format!("{DB_FILE}-shm")).exists()
}

#[test]
fn sperre_waehrend_passwort_ableitung_gewinnt() {
    let (_t, v) = tresor();
    let halt = anhalten(&v);
    let v2 = v.clone();
    let h = thread::spawn(move || v2.unlock_session(&PASSWORT));
    halt.erreicht.recv().unwrap();
    assert!(v.unlock_pending());
    v.lock();
    halt.weiter.send(()).unwrap();
    assert!(matches!(h.join().unwrap(), Err(Error::UnlockCancelled)));
    // Gesperrt: keine Verbindung, keine Sitzung, keine Operation.
    assert!(!v.is_unlocked());
    assert!(v.current_session().is_none());
    assert!(!v.unlock_pending());
    assert!(matches!(v.with_conn(|_, _| Ok(())), Err(Error::Locked)));
    // Die schon geöffnete Verbindung wurde geschlossen (WAL-Dateien weg).
    assert!(!wal_offen(&v));

    // Danach entsperrt eine neue Entsperrung normal.
    v.set_unlock_hook(None);
    let s = v.unlock_session(&PASSWORT).unwrap();
    assert!(v.is_current_session(s));
    let a: String = v
        .with_conn(|c, _| Ok(c.query_row("SELECT a FROM x", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(a, "da");
}

#[test]
fn sperre_waehrend_token_antwort_gewinnt() {
    let (_t, v) = tresor();
    v.unlock(&PASSWORT).unwrap();
    let geheim = zufall(20);
    let antwort = |c: &[u8]| {
        let mut m = Hmac::<Sha1>::new_from_slice(&geheim).unwrap();
        m.update(c);
        m.finalize().into_bytes().to_vec()
    };
    let req = Factor::new_request(Kind::OtpChallengeResponse, "12345678", 2).unwrap();
    let id = v
        .add_factor(&PASSWORT, &req, "Test", &antwort(&req.challenge))
        .unwrap()
        .id;
    v.lock();

    let halt = anhalten(&v);
    let req = v.factor_request(&id).unwrap();
    let a = antwort(&req.challenge);
    let (v2, id2) = (v.clone(), id.clone());
    let h = thread::spawn(move || v2.unlock_with_factor_session(&id2, &a));
    halt.erreicht.recv().unwrap();
    v.lock();
    halt.weiter.send(()).unwrap();
    assert!(matches!(h.join().unwrap(), Err(Error::UnlockCancelled)));
    assert!(!v.is_unlocked());
    assert!(!wal_offen(&v));
}

#[test]
fn alte_sitzung_bleibt_nach_neuem_entsperren_ungueltig() {
    let (_t, v) = tresor();
    let alt = v.unlock_session(&PASSWORT).unwrap();
    v.lock();
    let neu = v.unlock_session(&PASSWORT).unwrap();
    assert_ne!(alt, neu);
    assert!(!v.is_current_session(alt));
    assert!(v.is_current_session(neu));
}

#[test]
fn falsches_passwort_zaehlt_nicht_als_laufend() {
    let (_t, v) = tresor();
    let falsch: String = zufall(16).iter().map(|x| format!("{x:02x}")).collect();
    assert!(matches!(v.unlock(&falsch), Err(Error::WrongPassword)));
    assert!(!v.unlock_pending());
    assert!(!v.is_unlocked());
}

#[test]
fn parallel_entsperren_und_sperren_endet_gesperrt() {
    let (_t, v) = tresor();
    let mut handles = Vec::new();
    for i in 0..6 {
        let v = v.clone();
        handles.push(thread::spawn(move || {
            for _ in 0..3 {
                if i % 2 == 0 {
                    let _ = v.unlock(&PASSWORT);
                } else {
                    v.lock();
                }
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    // Eine abschließende Sperre gewinnt immer, auch gegen späte Entsperrungen.
    v.lock();
    let halt = anhalten(&v);
    let v2 = v.clone();
    let h = thread::spawn(move || v2.unlock(&PASSWORT));
    halt.erreicht.recv().unwrap();
    v.lock();
    halt.weiter.send(()).unwrap();
    let _ = h.join().unwrap();
    assert!(!v.is_unlocked());
    assert!(!v.unlock_pending());
}

#[test]
fn neustart_nach_abgebrochener_entsperrung() {
    let (t, v) = tresor();
    let halt = anhalten(&v);
    let v2 = v.clone();
    let h = thread::spawn(move || v2.unlock(&PASSWORT));
    halt.erreicht.recv().unwrap();
    v.lock();
    halt.weiter.send(()).unwrap();
    assert!(h.join().unwrap().is_err());
    drop(v);
    // Neuer Prozessstart: gesperrt geöffnet, normal entsperrbar.
    let v = Vault::open(&t.path().join("t")).unwrap();
    assert!(!v.is_unlocked());
    v.unlock(&PASSWORT).unwrap();
    assert!(v.is_unlocked());
}
