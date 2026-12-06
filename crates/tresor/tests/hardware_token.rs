//! Hardware-Token als zusätzlicher Faktor: Einrichten, Entsperren,
//! Ablehnung falscher Antworten und veränderter Kopfdaten, Passwort bleibt
//! gültig, Passwortwechsel behält Faktoren, alte Kopfdateien. Das Gerät ist
//! nachgestellt (HMAC-SHA1 mit zufälligem Geheimnis je Lauf).

use std::sync::LazyLock;

use hmac::{Hmac, Mac};
use sha1::Sha1;
use tresor::factor::{Factor, Kind};
use tresor::header::{HEADER_FILE, Header};
use tresor::{Error, KdfParams, Vault};

fn zufall(bytes: usize) -> Vec<u8> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).unwrap();
    buf
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

static PASSWORT: LazyLock<String> = LazyLock::new(|| hex(&zufall(16)));

/// Nachgestelltes Gerät: HMAC-SHA1 im Challenge-Response-Slot.
struct Token {
    geheim: Vec<u8>,
    serial: String,
}

impl Token {
    fn neu(serial: &str) -> Token {
        Token {
            geheim: zufall(20),
            serial: serial.into(),
        }
    }
    fn antwort(&self, challenge: &[u8]) -> Vec<u8> {
        let mut m = Hmac::<Sha1>::new_from_slice(&self.geheim).unwrap();
        m.update(challenge);
        m.finalize().into_bytes().to_vec()
    }
}

fn tresor() -> (tempfile::TempDir, Vault) {
    let tmp = tempfile::tempdir().unwrap();
    let v = Vault::create(&tmp.path().join("t"), &PASSWORT, KdfParams::MINIMUM).unwrap();
    (tmp, v)
}

fn einrichten(v: &Vault, t: &Token, name: &str) -> String {
    let req = Factor::new_request(Kind::OtpChallengeResponse, &t.serial, 2).unwrap();
    v.add_factor(&PASSWORT, &req, name, &t.antwort(&req.challenge))
        .unwrap()
        .id
}

#[test]
fn entsperren_mit_token_und_passwort_bleibt() {
    let (_t, v) = tresor();
    v.with_conn(|c, _| {
        Ok(c.execute_batch("CREATE TABLE x (a TEXT); INSERT INTO x VALUES ('da');")?)
    })
    .unwrap();
    let token = Token::neu("12345678");
    let id = einrichten(&v, &token, "YubiKey Büro");
    let liste = v.factors().unwrap();
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0].label, "YubiKey Büro");
    assert_eq!(liste[0].device, "12345678");
    v.lock();

    // Gesperrt: Challenge lesbar, Antwort des Geräts entsperrt.
    let req = v.factor_request(&id).unwrap();
    assert_eq!(req.slot, 2);
    v.unlock_with_factor(&id, &token.antwort(&req.challenge))
        .unwrap();
    let a: String = v
        .with_conn(|c, _| Ok(c.query_row("SELECT a FROM x", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(a, "da");
    v.lock();
    // Passwort bleibt Wiederherstellung.
    v.unlock(&PASSWORT).unwrap();
}

#[test]
fn falsches_geraet_und_falsche_id() {
    let (_t, v) = tresor();
    let echt = Token::neu("1111");
    let fremd = Token::neu("1111");
    let id = einrichten(&v, &echt, "Echt");
    v.lock();
    let req = v.factor_request(&id).unwrap();
    assert!(matches!(
        v.unlock_with_factor(&id, &fremd.antwort(&req.challenge)),
        Err(Error::WrongToken)
    ));
    assert!(!v.is_unlocked());
    assert!(matches!(
        v.unlock_with_factor("0000000000000000", &echt.antwort(&req.challenge)),
        Err(Error::WrongToken)
    ));
    // Antwort mit falscher Länge.
    assert!(v.unlock_with_factor(&id, &[1, 2, 3]).is_err());
    assert!(!v.is_unlocked());
}

#[test]
fn veraenderte_kopfdaten_werden_erkannt() {
    let (t, v) = tresor();
    let token = Token::neu("2222");
    let id = einrichten(&v, &token, "Token");
    v.lock();
    let dir = t.path().join("t");
    let req = v.factor_request(&id).unwrap();
    let antwort = token.antwort(&req.challenge);
    // Name, Gerät oder Slot ändern: Entpacken schlägt fehl (AAD).
    for feld in ["label", "device"] {
        let mut h = Header::load(&dir).unwrap();
        match feld {
            "label" => h.factors[0].label = "Anders".into(),
            _ => h.factors[0].device = "9999".into(),
        }
        h.store(&dir).unwrap();
        assert!(
            matches!(v.unlock_with_factor(&id, &antwort), Err(Error::WrongToken)),
            "{feld}"
        );
        // Zurücksetzen über ein frisches Original.
        let mut h = Header::load(&dir).unwrap();
        h.factors[0].label = "Token".into();
        h.factors[0].device = "2222".into();
        h.store(&dir).unwrap();
    }
    v.unlock_with_factor(&id, &antwort).unwrap();
    // Unbekanntes Feld im Faktor → Kopfdatei ungültig.
    v.lock();
    let p = dir.join(HEADER_FILE);
    let text =
        std::fs::read_to_string(&p)
            .unwrap()
            .replacen("\"slot\"", "\"extra\": 1, \"slot\"", 1);
    std::fs::write(&p, text).unwrap();
    assert!(matches!(Header::load(&dir), Err(Error::CorruptHeader)));
}

#[test]
fn einrichten_und_entfernen_nur_mit_passwort() {
    let (_t, v) = tresor();
    let token = Token::neu("3333");
    let req = Factor::new_request(Kind::OtpChallengeResponse, "3333", 2).unwrap();
    let falsch = hex(&zufall(16));
    assert!(matches!(
        v.add_factor(&falsch, &req, "X", &token.antwort(&req.challenge)),
        Err(Error::WrongPassword)
    ));
    let id = einrichten(&v, &token, "Token");
    // Doppelt einrichten abgelehnt.
    let req2 = Factor::new_request(Kind::OtpChallengeResponse, "3333", 2).unwrap();
    assert!(
        v.add_factor(&PASSWORT, &req2, "Nochmal", &token.antwort(&req2.challenge))
            .is_err()
    );
    assert!(matches!(
        v.remove_factor(&falsch, &id),
        Err(Error::WrongPassword)
    ));
    v.remove_factor(&PASSWORT, &id).unwrap();
    assert!(v.factors().unwrap().is_empty());
    // Gesperrt: nichts änderbar.
    v.lock();
    let req3 = Factor::new_request(Kind::OtpChallengeResponse, "3333", 2).unwrap();
    assert!(matches!(
        v.add_factor(&PASSWORT, &req3, "X", &token.antwort(&req3.challenge)),
        Err(Error::Locked)
    ));
    // Ungültige Kennung und Name.
    assert!(Factor::new_request(Kind::OtpChallengeResponse, "../x", 2).is_err());
    v.unlock(&PASSWORT).unwrap();
    let req4 = Factor::new_request(Kind::OtpChallengeResponse, "4444", 2).unwrap();
    assert!(
        v.add_factor(&PASSWORT, &req4, "  ", &token.antwort(&req4.challenge))
            .is_err()
    );
}

#[test]
fn passwortwechsel_behaelt_faktoren() {
    let (_t, v) = tresor();
    let token = Token::neu("5555");
    let id = einrichten(&v, &token, "Token");
    let neu = hex(&zufall(16));
    v.change_password(&PASSWORT, &neu).unwrap();
    v.lock();
    let req = v.factor_request(&id).unwrap();
    v.unlock_with_factor(&id, &token.antwort(&req.challenge))
        .unwrap();
    v.lock();
    v.unlock(&neu).unwrap();
}

#[test]
fn alte_kopfdatei_ohne_faktoren() {
    let (t, v) = tresor();
    v.lock();
    let dir = t.path().join("t");
    let text = std::fs::read_to_string(dir.join(HEADER_FILE)).unwrap();
    assert!(!text.contains("factors"), "ohne Faktoren kein neues Feld");
    assert!(v.factors().unwrap().is_empty());
    v.unlock(&PASSWORT).unwrap();
}
