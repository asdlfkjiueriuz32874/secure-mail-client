//! #181: Zurücksetzen entfernt Kopfdatei, Datenbank und alle
//! SQLite-Begleitdateien (WAL, SHM, Journal) sowie Zwischenstände der
//! Schlüsselerneuerung; fremde Dateien bleiben. Nur synthetische Daten.

use std::fs;

use tresor::header::HEADER_FILE;
use tresor::{DB_FILE, KdfParams, Vault};

#[test]
fn entfernt_alle_tresordateien() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("t");
    let mut pw = [0u8; 16];
    getrandom::fill(&mut pw).unwrap();
    let pw: String = pw.iter().map(|x| format!("{x:02x}")).collect();
    let v = Vault::create(&dir, &pw, KdfParams::MINIMUM).unwrap();
    v.with_conn(|c, _| {
        Ok(c.execute_batch("CREATE TABLE x (a TEXT); INSERT INTO x VALUES ('synthetisch');")?)
    })
    .unwrap();
    v.lock();
    drop(v);
    // Begleitdateien, wie sie nach einem Absturz liegen bleiben können.
    let begleit = [
        format!("{DB_FILE}-wal"),
        format!("{DB_FILE}-shm"),
        format!("{DB_FILE}-journal"),
        format!("{HEADER_FILE}.neu"),
        format!("{HEADER_FILE}.rotation"),
    ];
    for b in &begleit {
        fs::write(dir.join(b), b"rest").unwrap();
    }
    fs::write(dir.join("fremd.txt"), b"bleibt").unwrap();
    Vault::reset(&dir).unwrap();
    assert!(!dir.join(HEADER_FILE).exists());
    assert!(!dir.join(DB_FILE).exists());
    for b in &begleit {
        assert!(!dir.join(b).exists(), "{b} bleibt liegen");
    }
    assert_eq!(fs::read(dir.join("fremd.txt")).unwrap(), b"bleibt");
}
