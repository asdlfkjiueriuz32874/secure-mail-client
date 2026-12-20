//! #178: `VaultDb::check` vor jeder Rückgabe von Klartext, der außerhalb
//! der Datenbank entstand. Nach einer Sperre gilt die Sitzung nie wieder.

use std::sync::Arc;

use mailkern::Error;
use mailkern::store::{Db, VaultDb};
use tresor::{KdfParams, Vault};

#[test]
fn sitzung_gilt_nur_bis_zur_sperre() {
    let tmp = tempfile::tempdir().unwrap();
    let pw = testserver::random_secret();
    let vault = Arc::new(Vault::create(&tmp.path().join("t"), &pw, KdfParams::MINIMUM).unwrap());
    let db = VaultDb::new(vault.clone()).unwrap();
    db.check().unwrap();
    assert_eq!(Some(db.session()), vault.current_session());
    vault.lock();
    assert!(matches!(db.check(), Err(Error::Cancelled)));
    vault.unlock(&pw).unwrap();
    // Alter Auftrag bleibt ungültig, neuer gilt.
    assert!(matches!(db.check(), Err(Error::Cancelled)));
    assert!(matches!(db.run(|_| Ok(())), Err(Error::Cancelled)));
    VaultDb::new(vault).unwrap().check().unwrap();
}
