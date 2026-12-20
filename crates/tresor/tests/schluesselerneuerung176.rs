//! #176: Erneuerung des Datenschlüssels widerruft alte Kopfdateien,
//! Passwörter und Token-Antworten gegen die aktuelle Datenbank;
//! Abbruch an jeder Stufe hinterlässt einen vollständigen alten oder neuen
//! Stand und wird beim nächsten Entsperren fortgesetzt bzw. verworfen.
//! #177: rollierende Challenge. Nur synthetische Daten.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use hmac::{Hmac, Mac};
use sha1::Sha1;
use tresor::factor::{Factor, Kind};
use tresor::header::{HEADER_FILE, Header, ROTATION_FILE};
use tresor::{Error, KdfParams, Vault};

fn zufall_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

static ALT: LazyLock<String> = LazyLock::new(|| zufall_hex(16));
static NEU: LazyLock<String> = LazyLock::new(|| zufall_hex(16));

struct Token(Vec<u8>);
impl Token {
    fn neu() -> Token {
        let mut g = vec![0u8; 20];
        getrandom::fill(&mut g).unwrap();
        Token(g)
    }
    fn antwort(&self, c: &[u8]) -> Vec<u8> {
        let mut m = Hmac::<Sha1>::new_from_slice(&self.0).unwrap();
        m.update(c);
        m.finalize().into_bytes().to_vec()
    }
}

fn tresor() -> (tempfile::TempDir, Vault) {
    let t = tempfile::tempdir().unwrap();
    let v = Vault::create(&t.path().join("t"), &ALT, KdfParams::MINIMUM).unwrap();
    v.with_conn(|c, _| {
        Ok(c.execute_batch(
            "CREATE TABLE notiz (a TEXT); INSERT INTO notiz VALUES ('synthetisch');",
        )?)
    })
    .unwrap();
    (t, v)
}

fn notiz(v: &Vault) -> String {
    v.with_conn(|c, _| Ok(c.query_row("SELECT a FROM notiz", [], |r| r.get(0))?))
        .unwrap()
}

fn kopie(dir: &Path) -> Vec<u8> {
    fs::read(dir.join(HEADER_FILE)).unwrap()
}

fn zurueckspielen(dir: &Path, alt: &[u8]) {
    fs::write(dir.join(HEADER_FILE), alt).unwrap();
}

fn einrichten(v: &Vault, t: &Token) -> String {
    let req = Factor::new_request(Kind::OtpChallengeResponse, "12345678", 2).unwrap();
    v.add_factor(&ALT, &req, "Test", &t.antwort(&req.challenge))
        .unwrap()
        .id
}

#[test]
fn alte_kopfdatei_mit_altem_passwort_scheitert_nach_erneuerung() {
    let (_t, v) = tresor();
    let dir = v.dir().to_owned();
    let alt = kopie(&dir);
    v.rotate_key(&ALT, Some(&NEU)).unwrap();
    // Weiter entsperrt, Daten unverändert.
    assert_eq!(notiz(&v), "synthetisch");
    let h = Header::load(&dir).unwrap();
    assert_eq!(h.generation, 1);
    assert_eq!(h.version, 2);
    assert!(!dir.join(ROTATION_FILE).exists());
    v.lock();
    assert!(matches!(v.unlock(&ALT), Err(Error::WrongPassword)));
    v.unlock(&NEU).unwrap();
    assert_eq!(notiz(&v), "synthetisch");
    v.lock();
    // Angreifer spielt die alte Kopfdatei zurück: altes Passwort öffnet
    // die aktuelle Datenbank nicht mehr.
    let aktuell = kopie(&dir);
    zurueckspielen(&dir, &alt);
    assert!(v.unlock(&ALT).is_err());
    assert!(!v.is_unlocked());
    zurueckspielen(&dir, &aktuell);
    v.unlock(&NEU).unwrap();
}

#[test]
fn alte_token_antwort_mit_alter_kopfdatei_scheitert_nach_erneuerung() {
    let (_t, v) = tresor();
    let dir = v.dir().to_owned();
    let token = Token::neu();
    let id = einrichten(&v, &token);
    let alt = kopie(&dir);
    let req = v.factor_request(&id).unwrap();
    let alte_antwort = token.antwort(&req.challenge);
    v.rotate_key(&ALT, None).unwrap();
    // Alle Token sind entfernt.
    assert!(v.factors().unwrap().is_empty());
    v.lock();
    zurueckspielen(&dir, &alt);
    assert!(v.unlock_with_factor(&id, &alte_antwort).is_err());
    assert!(!v.is_unlocked());
}

#[test]
fn routine_passwortwechsel_verpackt_nur_neu() {
    // Ohne Erneuerung bleibt die dokumentierte Grenze: eine alte Kopfdatei
    // mit altem Passwort öffnet dieselbe Datenbank.
    let (_t, v) = tresor();
    let dir = v.dir().to_owned();
    let alt = kopie(&dir);
    v.change_password(&ALT, &NEU).unwrap();
    v.lock();
    v.unlock(&NEU).unwrap();
    v.lock();
    zurueckspielen(&dir, &alt);
    v.unlock(&ALT).unwrap();
    assert_eq!(notiz(&v), "synthetisch");
}

#[test]
fn faktorliste_gehoert_zu_den_authentifizierten_daten() {
    let (_t, v) = tresor();
    let dir = v.dir().to_owned();
    einrichten(&v, &Token::neu());
    v.lock();
    // Faktor aus der Kopfdatei streichen: Passwort-Fach passt nicht mehr.
    let mut h = Header::load(&dir).unwrap();
    h.factors.clear();
    h.store(&dir).unwrap();
    assert!(matches!(v.unlock(&ALT), Err(Error::WrongPassword)));
}

#[test]
fn faktor_mit_fremder_generation_ist_ungueltig() {
    let (_t, v) = tresor();
    let dir = v.dir().to_owned();
    einrichten(&v, &Token::neu());
    let mut h = Header::load(&dir).unwrap();
    h.factors[0].generation = Some(7);
    h.store(&dir).unwrap();
    assert!(matches!(Header::load(&dir), Err(Error::CorruptHeader)));
}

/// Abbruch an jeder Stufe, danach „Neustart“ und Entsperren.
#[test]
fn abbruch_an_jeder_stufe_ist_konsistent() {
    for stufe in 1..=3u8 {
        let (t, v) = tresor();
        let dir = t.path().join("t");
        v.set_rotation_fault(Some(stufe));
        assert!(v.rotate_key(&ALT, Some(&NEU)).is_err(), "Stufe {stufe}");
        v.set_rotation_fault(None);
        drop(v);
        let v = Vault::open(&dir).unwrap();
        if stufe == 1 {
            // Noch nicht neu verschlüsselt: vollständiger alter Stand.
            assert!(v.unlock(&NEU).is_err(), "Stufe {stufe}");
            v.unlock(&ALT).unwrap();
            assert!(!dir.join(ROTATION_FILE).exists());
            assert_eq!(Header::load(&dir).unwrap().generation, 0);
        } else {
            // Neu verschlüsselt: das alte Passwort öffnet nichts mehr, das
            // neue vollendet die Erneuerung.
            assert!(v.unlock(&ALT).is_err(), "Stufe {stufe}");
            assert!(!v.is_unlocked());
            v.unlock(&NEU).unwrap();
            assert!(!dir.join(ROTATION_FILE).exists());
            assert_eq!(Header::load(&dir).unwrap().generation, 1);
        }
        assert_eq!(notiz(&v), "synthetisch", "Stufe {stufe}");
        // Danach normal weiter nutzbar.
        v.lock();
        v.unlock(if stufe == 1 { &ALT } else { &NEU }).unwrap();
    }
}

#[test]
fn abbruch_ohne_passwortwechsel_wird_vollendet() {
    let (t, v) = tresor();
    let dir = t.path().join("t");
    v.set_rotation_fault(Some(2));
    assert!(v.rotate_key(&ALT, None).is_err());
    drop(v);
    let v = Vault::open(&dir).unwrap();
    v.unlock(&ALT).unwrap();
    assert_eq!(Header::load(&dir).unwrap().generation, 1);
    assert_eq!(notiz(&v), "synthetisch");
}

#[test]
fn token_bei_unterbrochener_erneuerung_verweist_aufs_passwort() {
    let (t, v) = tresor();
    let dir = t.path().join("t");
    let token = Token::neu();
    let id = einrichten(&v, &token);
    v.set_rotation_fault(Some(2));
    assert!(v.rotate_key(&ALT, None).is_err());
    drop(v);
    let v = Vault::open(&dir).unwrap();
    let req = v.factor_request(&id).unwrap();
    assert!(matches!(
        v.unlock_with_factor(&id, &token.antwort(&req.challenge)),
        Err(Error::RotationPending)
    ));
    v.unlock(&ALT).unwrap();
}

#[test]
fn erneuerung_nur_entsperrt_und_mit_richtigem_passwort() {
    let (_t, v) = tresor();
    assert!(matches!(
        v.rotate_key(&NEU, None),
        Err(Error::WrongPassword)
    ));
    // Zu kurzes neues Passwort (4 Zeichen, zur Laufzeit erzeugt).
    let kurz = zufall_hex(2);
    assert!(matches!(
        v.rotate_key(&ALT, Some(&kurz)),
        Err(Error::WeakPassword(_))
    ));
    v.lock();
    assert!(matches!(v.rotate_key(&ALT, None), Err(Error::Locked)));
    v.unlock(&ALT).unwrap();
    assert_eq!(Header::load(v.dir()).unwrap().generation, 0);
}

// --------------------------------------------------------- #177 Challenge

#[test]
fn aufgezeichnete_antwort_gilt_nach_dem_rollieren_nicht_mehr() {
    let (_t, v) = tresor();
    let token = Token::neu();
    let id = einrichten(&v, &token);
    v.lock();
    let req = v.factor_request(&id).unwrap();
    let aufgezeichnet = token.antwort(&req.challenge);
    v.unlock_with_factor(&id, &aufgezeichnet).unwrap();
    let f = Header::load(v.dir()).unwrap().factors[0].clone();
    let next = f.roll_request().unwrap();
    assert_ne!(next.challenge, req.challenge);
    v.roll_factor(&id, &aufgezeichnet, &next, &token.antwort(&next.challenge))
        .unwrap();
    v.lock();
    assert!(matches!(
        v.unlock_with_factor(&id, &aufgezeichnet),
        Err(Error::WrongToken)
    ));
    let req2 = v.factor_request(&id).unwrap();
    assert_eq!(req2.challenge, next.challenge);
    v.unlock_with_factor(&id, &token.antwort(&req2.challenge))
        .unwrap();
    assert_eq!(notiz(&v), "synthetisch");
    // Passwort bleibt gültig.
    v.lock();
    v.unlock(&ALT).unwrap();
}

#[test]
fn fehlgeschlagenes_rollieren_laesst_die_alte_challenge_gueltig() {
    let (_t, v) = tresor();
    let token = Token::neu();
    let fremd = Token::neu();
    let id = einrichten(&v, &token);
    let req = v.factor_request(&id).unwrap();
    let antwort = token.antwort(&req.challenge);
    let f = Header::load(v.dir()).unwrap().factors[0].clone();
    let next = f.roll_request().unwrap();
    // Falsche bisherige Antwort (fremdes Gerät): nichts ändert sich.
    assert!(
        v.roll_factor(
            &id,
            &fremd.antwort(&req.challenge),
            &next,
            &fremd.antwort(&next.challenge)
        )
        .is_err()
    );
    // Anfrage für einen anderen Faktor: abgelehnt.
    let andere = Factor::new_request(Kind::OtpChallengeResponse, "12345678", 2).unwrap();
    assert!(
        v.roll_factor(&id, &antwort, &andere, &token.antwort(&andere.challenge))
            .is_err()
    );
    // Abbruch vor dem Rollieren (z. B. keine zweite Berührung): alte gilt.
    v.lock();
    v.unlock_with_factor(&id, &antwort).unwrap();
    // Gesperrt kein Rollieren.
    v.lock();
    assert!(matches!(
        v.roll_factor(&id, &antwort, &next, &token.antwort(&next.challenge)),
        Err(Error::Locked)
    ));
}
