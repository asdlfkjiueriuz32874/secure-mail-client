//! FIDO2-Faktor mit nachgestelltem Gerät: Einrichten mit PIN, Entsperren,
//! falsche PIN, Sperre, fremder Token, Token ohne PIN oder ohne
//! hmac-secret. Geheimnisse und PINs entstehen je Lauf.

use std::cell::{Cell, RefCell};

use hmac::{Hmac, Mac};
use hwtoken::{Authenticator, DeviceInfo, Error, enroll, respond};
use sha2::Sha256;
use tresor::{KdfParams, Vault};
use zeroize::Zeroizing;

fn zufall(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).unwrap();
    b
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Nachgestellter Token: hmac-secret = HMAC-SHA256(Geheimnis der Kennung, Salt).
struct Token {
    pin: Option<String>,
    hmac: bool,
    retries: Cell<i32>,
    creds: RefCell<Vec<(Vec<u8>, Vec<u8>)>>,
    calls: Cell<u32>,
}

impl Token {
    fn neu(pin: Option<&str>) -> Token {
        Token {
            pin: pin.map(str::to_owned),
            hmac: true,
            retries: Cell::new(8),
            creds: RefCell::new(Vec::new()),
            calls: Cell::new(0),
        }
    }
    fn pruefe(&self, pin: &str) -> Result<(), Error> {
        if self.retries.get() <= 0 {
            return Err(Error::PinBlocked);
        }
        match &self.pin {
            None => Err(Error::PinNotSet),
            Some(p) if p == pin => {
                self.retries.set(8);
                Ok(())
            }
            Some(_) => {
                self.retries.set(self.retries.get() - 1);
                Err(Error::WrongPin(Some(self.retries.get())))
            }
        }
    }
}

impl Authenticator for Token {
    fn info(&self) -> Result<DeviceInfo, Error> {
        Ok(DeviceInfo {
            name: "Test-Token".into(),
            hmac_secret: self.hmac,
            pin_set: self.pin.is_some(),
        })
    }
    fn create(&self, pin: &str, challenge: &[u8]) -> Result<Vec<u8>, Error> {
        assert_eq!(challenge.len(), 32);
        self.pruefe(pin)?;
        let id = zufall(48);
        self.creds.borrow_mut().push((id.clone(), zufall(32)));
        Ok(id)
    }
    fn hmac_secret(
        &self,
        credential: &[u8],
        salt: &[u8; 32],
        pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>, Error> {
        self.calls.set(self.calls.get() + 1);
        self.pruefe(pin)?;
        let creds = self.creds.borrow();
        let (_, geheim) = creds
            .iter()
            .find(|(id, _)| id == credential)
            .ok_or(Error::WrongToken)?;
        let mut m = Hmac::<Sha256>::new_from_slice(geheim).unwrap();
        m.update(salt);
        Ok(Zeroizing::new(m.finalize().into_bytes().into()))
    }
}

fn tresor() -> (tempfile::TempDir, Vault, String) {
    let tmp = tempfile::tempdir().unwrap();
    let pw = hex(&zufall(16));
    let v = Vault::create(&tmp.path().join("t"), &pw, KdfParams::MINIMUM).unwrap();
    (tmp, v, pw)
}

#[test]
fn einrichten_und_entsperren_mit_pin() {
    let (_t, v, pw) = tresor();
    let pin = hex(&zufall(4));
    let token = Token::neu(Some(&pin));
    let (req, out) = enroll(&token, &pin).unwrap();
    let info = v
        .add_factor(&pw, &req, "Token2 Büro", out.as_ref())
        .unwrap();
    assert_eq!(info.kind, tresor::factor::Kind::Fido2HmacSecret);
    v.lock();
    let req = v.factor_request(&info.id).unwrap();
    let out = respond(&token, &req, &pin).unwrap();
    v.unlock_with_factor(&info.id, out.as_ref()).unwrap();
    assert!(v.is_unlocked());
}

#[test]
fn falsche_pin_zaehlt_und_sperrt() {
    let (_t, v, pw) = tresor();
    let pin = hex(&zufall(4));
    let token = Token::neu(Some(&pin));
    let (req, out) = enroll(&token, &pin).unwrap();
    let id = v.add_factor(&pw, &req, "Token", out.as_ref()).unwrap().id;
    v.lock();
    let req = v.factor_request(&id).unwrap();
    assert_eq!(
        respond(&token, &req, "0000-falsch"),
        Err(Error::WrongPin(Some(7)))
    );
    for _ in 0..7 {
        let _ = respond(&token, &req, "0000-falsch");
    }
    assert_eq!(respond(&token, &req, &pin), Err(Error::PinBlocked));
    assert!(!v.is_unlocked());
}

#[test]
fn pin_ist_pflicht() {
    // Token ohne gesetzte PIN: Einrichtung abgelehnt, nichts angelegt.
    let ohne = Token::neu(None);
    assert_eq!(enroll(&ohne, "1234").map(|_| ()), Err(Error::PinNotSet));
    assert!(ohne.creds.borrow().is_empty());
    // Leere oder zu lange PIN wird gar nicht erst gesendet.
    let mit = Token::neu(Some("1234"));
    assert_eq!(enroll(&mit, "").map(|_| ()), Err(Error::PinInvalidFormat));
    assert_eq!(
        enroll(&mit, &"9".repeat(64)).map(|_| ()),
        Err(Error::PinInvalidFormat)
    );
    assert_eq!(mit.calls.get(), 0);
}

#[test]
fn ohne_hmac_secret_und_fremder_token() {
    let mut alt = Token::neu(Some("1234"));
    alt.hmac = false;
    assert_eq!(enroll(&alt, "1234").map(|_| ()), Err(Error::NoHmacSecret));

    let (_t, v, pw) = tresor();
    let echt = Token::neu(Some("1234"));
    let fremd = Token::neu(Some("1234"));
    let (req, out) = enroll(&echt, "1234").unwrap();
    let id = v.add_factor(&pw, &req, "Echt", out.as_ref()).unwrap().id;
    v.lock();
    let req = v.factor_request(&id).unwrap();
    assert_eq!(respond(&fremd, &req, "1234"), Err(Error::WrongToken));
    assert!(!v.is_unlocked());
}

#[test]
fn fehlertexte_ohne_geheimnisse() {
    for e in [
        Error::NoDevice,
        Error::PinNotSet,
        Error::WrongPin(Some(3)),
        Error::PinBlocked,
        Error::Timeout,
        Error::WrongToken,
        Error::NoHmacSecret,
    ] {
        let t = e.to_string();
        assert!(!t.is_empty() && !t.contains("0x"), "{t}");
    }
    assert_eq!(
        Error::WrongPin(Some(3)).to_string(),
        "PIN falsch. Noch 3 Versuche."
    );
}

/// Wie Windows: PIN fragt das System, die App gibt keine weiter.
struct SystemDialog(Token);

impl Authenticator for SystemDialog {
    fn info(&self) -> Result<DeviceInfo, Error> {
        self.0.info()
    }
    fn create(&self, _pin: &str, challenge: &[u8]) -> Result<Vec<u8>, Error> {
        let pin = self.0.pin.clone().ok_or(Error::PinNotSet)?;
        self.0.create(&pin, challenge)
    }
    fn hmac_secret(
        &self,
        c: &[u8],
        input: &[u8; 32],
        _pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>, Error> {
        let pin = self.0.pin.clone().ok_or(Error::PinNotSet)?;
        self.0.hmac_secret(c, input, &pin)
    }
    fn pin_in_app(&self) -> bool {
        false
    }
}

#[test]
fn systemdialog_ohne_pin_in_der_app() {
    let (_t, v, pw) = tresor();
    let dev = SystemDialog(Token::neu(Some("2468")));
    let (req, out) = enroll(&dev, "").unwrap();
    let id = v.add_factor(&pw, &req, "Windows", out.as_ref()).unwrap().id;
    v.lock();
    let req = v.factor_request(&id).unwrap();
    let out = respond(&dev, &req, "").unwrap();
    v.unlock_with_factor(&id, out.as_ref()).unwrap();
}

#[test]
fn prf_salt_nach_webauthn() {
    use sha2::Digest;
    let input = [7u8; 32];
    let mut erwartet = sha2::Sha256::new();
    erwartet.update(b"WebAuthn PRF\x00");
    erwartet.update(input);
    let e: [u8; 32] = erwartet.finalize().into();
    assert_eq!(hwtoken::prf_salt(&input), e);
    assert_ne!(hwtoken::prf_salt(&input), input);
}
