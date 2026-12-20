//! #178/#182: `Vault::while_session` führt Seiteneffekte mit Klartext
//! (Systemmeldung, Übergabe) nur in der gültigen Sitzung aus; eine Sperre
//! wartet, bis der Seiteneffekt fertig ist, und kann nicht dazwischenfallen.
//! Nach Sperre und erneutem Entsperren gilt die alte Sitzung nie wieder.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, mpsc};
use std::thread;
use std::time::Duration;

use tresor::{Error, KdfParams, Vault};

static PASSWORT: LazyLock<String> = LazyLock::new(|| {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
});

fn tresor() -> (tempfile::TempDir, Arc<Vault>) {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &PASSWORT, KdfParams::MINIMUM).unwrap();
    (tmp, Arc::new(v))
}

#[test]
fn nur_in_der_gueltigen_sitzung() {
    let (_t, v) = tresor();
    let s = v.current_session().unwrap();
    assert_eq!(v.while_session(s, || 7).unwrap(), 7);
    v.lock();
    let lief = AtomicBool::new(false);
    assert!(matches!(
        v.while_session(s, || lief.store(true, Ordering::SeqCst)),
        Err(Error::Locked)
    ));
    // Erneut entsperrt: die alte Sitzung bleibt ungültig.
    v.unlock(&PASSWORT).unwrap();
    assert!(
        v.while_session(s, || lief.store(true, Ordering::SeqCst))
            .is_err()
    );
    assert!(!lief.load(Ordering::SeqCst));
    let neu = v.current_session().unwrap();
    assert!(v.while_session(neu, || ()).is_ok());
}

#[test]
fn sperre_faellt_nicht_zwischen_pruefung_und_anzeige() {
    let (_t, v) = tresor();
    let s = v.current_session().unwrap();
    let (tx_drin, rx_drin) = mpsc::channel();
    let (tx_weiter, rx_weiter) = mpsc::channel::<()>();
    let angezeigt = Arc::new(AtomicBool::new(false));
    let (v2, a2) = (v.clone(), angezeigt.clone());
    let h = thread::spawn(move || {
        v2.while_session(s, || {
            tx_drin.send(()).unwrap();
            rx_weiter.recv().unwrap();
            a2.store(true, Ordering::SeqCst);
        })
    });
    rx_drin.recv().unwrap();
    // Sperre während der „Anzeige“: sie wartet, bis diese fertig ist.
    let v3 = v.clone();
    let sperre = thread::spawn(move || v3.lock());
    thread::sleep(Duration::from_millis(50));
    assert!(!sperre.is_finished(), "Sperre darf nicht dazwischenfallen");
    tx_weiter.send(()).unwrap();
    h.join().unwrap().unwrap();
    sperre.join().unwrap();
    assert!(angezeigt.load(Ordering::SeqCst));
    assert!(!v.is_unlocked());
    // Danach nie wieder.
    assert!(v.while_session(s, || ()).is_err());
}
