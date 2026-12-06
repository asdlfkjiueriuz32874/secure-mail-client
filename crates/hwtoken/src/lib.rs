//! Hardware-Token als Entsperr-Faktor: FIDO2/CTAP2 mit der Erweiterung
//! `hmac-secret` (Token2, YubiKey, Nitrokey, SoloKey …). PIN ist Pflicht.
//!
//! - Einrichten: Token erzeugt eine Zugangskennung (Credential, nicht
//!   residente Kennung) für die feste RP-ID [`RP_ID`]; danach liefert
//!   `hmac-secret` zu einem Salt 32 Byte, die nur dieses Gerät mit dieser
//!   Kennung erzeugen kann. Daraus leitet der Tresor den Schlüssel ab
//!   (`tresor::factor`).
//! - Entsperren: gleiches Salt (SHA-256 der gespeicherten Challenge), gleiche
//!   Kennung, PIN und Berührung.
//! - Die PIN wird bei jedem Vorgang verlangt (`userVerification`); ohne
//!   gesetzte PIN lehnt die Einrichtung ab. Falsche PINs zählt das Gerät;
//!   nach mehreren Fehlversuchen sperrt es sich selbst.
//!
//! Windows: Seit Windows 10 1903 dürfen nur Programme mit
//! Administratorrechten direkt mit FIDO-Geräten sprechen; sonst meldet
//! [`Error::NoDevice`] einen Hinweis (Anbindung über die Windows-WebAuthn-API
//! ist ein eigener Schritt).

use sha2::{Digest, Sha256};
use tresor::factor::{Factor, Kind, Request};
use zeroize::Zeroizing;

/// Feste Kennung der „Website“ für den Token (nur intern, keine Domain).
pub const RP_ID: &str = "secure-mail-client.local";
/// PIN-Länge laut CTAP2: 4 bis 63 Byte.
const PIN_MIN: usize = 4;
const PIN_MAX: usize = 63;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Kein FIDO2-Gerät gefunden (oder kein Zugriff).
    NoDevice,
    /// Mehrere Geräte gleichzeitig: bitte nur eines anstecken.
    MultipleDevices,
    /// Gerät kann kein `hmac-secret`.
    NoHmacSecret,
    /// Auf dem Gerät ist keine PIN gesetzt.
    PinNotSet,
    /// PIN fehlt oder hat eine ungültige Länge.
    PinInvalidFormat,
    /// PIN falsch; Anzahl verbleibender Versuche, wenn bekannt.
    WrongPin(Option<i32>),
    /// PIN gesperrt (Gerät zurücksetzen nötig) bzw. bis zum Neuanstecken.
    PinBlocked,
    /// Keine Berührung innerhalb der Zeit oder abgelehnt.
    Timeout,
    /// Dieses Gerät kennt die gespeicherte Kennung nicht.
    WrongToken,
    /// Sonstiger Fehler des Geräts (Text ohne Geheimnisse).
    Device(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NoDevice => f.write_str(if cfg!(windows) {
                "Kein FIDO2-Token gefunden. Unter Windows ist der direkte Zugriff nur mit Administratorrechten möglich."
            } else {
                "Kein FIDO2-Token gefunden. Bitte den Token anstecken."
            }),
            Error::MultipleDevices => f.write_str("Mehrere FIDO2-Token gefunden. Bitte nur einen anstecken."),
            Error::NoHmacSecret => f.write_str("Dieser Token unterstützt hmac-secret nicht und kann den Tresor nicht entsperren."),
            Error::PinNotSet => f.write_str("Auf dem Token ist keine PIN gesetzt. Bitte zuerst eine PIN festlegen (z. B. mit der Software des Herstellers)."),
            Error::PinInvalidFormat => f.write_str("Bitte die PIN des Tokens eingeben (4 bis 63 Zeichen)."),
            Error::WrongPin(Some(n)) => write!(f, "PIN falsch. Noch {n} Versuche."),
            Error::WrongPin(None) => f.write_str("PIN falsch."),
            Error::PinBlocked => f.write_str("Die PIN des Tokens ist gesperrt. Token abziehen und neu anstecken bzw. mit der Herstellersoftware zurücksetzen."),
            Error::Timeout => f.write_str("Keine Berührung des Tokens. Bitte erneut versuchen und den Token berühren."),
            Error::WrongToken => f.write_str("Dieser Token ist für den Tresor nicht eingerichtet."),
            Error::Device(m) => write!(f, "Fehler des Tokens: {m}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Angestecktes Gerät.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    pub hmac_secret: bool,
    pub pin_set: bool,
}

/// Zugriff auf ein FIDO2-Gerät (echt über USB/HID oder nachgestellt).
pub trait Authenticator {
    fn info(&self) -> Result<DeviceInfo>;
    /// Neue Kennung mit `hmac-secret` anlegen (PIN, Berührung).
    fn create(&self, pin: &str, challenge: &[u8]) -> Result<Vec<u8>>;
    /// `hmac-secret` zum Salt (PIN, Berührung).
    fn hmac_secret(
        &self,
        credential: &[u8],
        salt: &[u8; 32],
        pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>>;
}

fn check_pin(pin: &str) -> Result<()> {
    if pin.len() < PIN_MIN || pin.len() > PIN_MAX || pin.chars().any(char::is_control) {
        return Err(Error::PinInvalidFormat);
    }
    Ok(())
}

/// Salt für `hmac-secret` aus der gespeicherten Challenge.
pub fn salt_for(challenge: &[u8]) -> [u8; 32] {
    Sha256::digest(challenge).into()
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Einrichten: prüft PIN-Pflicht und hmac-secret, legt eine Kennung an und
/// holt die Antwort für eine neue Challenge. Ergebnis geht an
/// `Vault::add_factor`.
pub fn enroll(dev: &dyn Authenticator, pin: &str) -> Result<(Request, Zeroizing<[u8; 32]>)> {
    check_pin(pin)?;
    let info = dev.info()?;
    if !info.hmac_secret {
        return Err(Error::NoHmacSecret);
    }
    if !info.pin_set {
        return Err(Error::PinNotSet);
    }
    let seed = tresor::kdf::random_bytes::<32>().map_err(|e| Error::Device(e.to_string()))?;
    let credential = dev.create(pin, seed.as_ref())?;
    if credential.is_empty() || credential.len() > 512 {
        return Err(Error::Device("unerwartete Kennung".into()));
    }
    let req = Factor::new_request(Kind::Fido2HmacSecret, &to_hex(&credential), 0)
        .map_err(|e| Error::Device(e.to_string()))?;
    let out = dev.hmac_secret(&credential, &salt_for(&req.challenge), pin)?;
    Ok((req, out))
}

/// Antwort für einen eingerichteten Faktor (Entsperren).
pub fn respond(dev: &dyn Authenticator, req: &Request, pin: &str) -> Result<Zeroizing<[u8; 32]>> {
    check_pin(pin)?;
    if req.kind != Kind::Fido2HmacSecret {
        return Err(Error::WrongToken);
    }
    let credential = from_hex(&req.device).ok_or(Error::WrongToken)?;
    dev.hmac_secret(&credential, &salt_for(&req.challenge), pin)
}

// ----------------------------------------------------------------- USB/HID

/// Echtes Gerät über USB/HID (`ctap-hid-fido2`).
pub struct Hid {
    key: ctap_hid_fido2::FidoKeyHid,
}

fn cfg() -> ctap_hid_fido2::LibCfg {
    let mut c = ctap_hid_fido2::LibCfg::init();
    // Keine Ausgaben der Bibliothek auf stdout/stderr.
    c.enable_log = false;
    c.enable_keep_alive_msg = false;
    c.keep_alive_msg = String::new();
    c
}

/// Fehlertexte der Bibliothek (CTAP-Statuscodes) einordnen.
fn map_err(e: impl std::fmt::Display) -> Error {
    let m = e.to_string();
    if m.contains("PIN_INVALID") {
        Error::WrongPin(None)
    } else if m.contains("PIN_BLOCKED") || m.contains("PIN_AUTH_BLOCKED") {
        Error::PinBlocked
    } else if m.contains("PIN_NOT_SET") {
        Error::PinNotSet
    } else if m.contains("NO_CREDENTIALS") || m.contains("INVALID_CREDENTIAL") {
        Error::WrongToken
    } else if m.contains("USER_ACTION_TIMEOUT")
        || m.contains("OPERATION_DENIED")
        || m.contains("KEEPALIVE_CANCEL")
    {
        Error::Timeout
    } else if m.contains("not found") {
        Error::NoDevice
    } else {
        // Nur die erste Zeile, gekürzt; enthält keine Eingaben.
        Error::Device(m.lines().next().unwrap_or("").chars().take(120).collect())
    }
}

impl Hid {
    /// Genau ein angestecktes FIDO-Gerät öffnen.
    pub fn open() -> Result<Hid> {
        let mut devs = ctap_hid_fido2::get_fidokey_devices();
        match devs.len() {
            0 => Err(Error::NoDevice),
            1 => {
                let d = devs.pop().ok_or(Error::NoDevice)?;
                let key = ctap_hid_fido2::FidoKeyHid::new(&[d.param], &cfg()).map_err(map_err)?;
                Ok(Hid { key })
            }
            _ => Err(Error::MultipleDevices),
        }
    }

    /// Name des angesteckten Geräts, ohne es zu öffnen (für die Anzeige).
    pub fn present() -> Vec<String> {
        ctap_hid_fido2::get_fidokey_devices()
            .into_iter()
            .map(|d| d.product_string)
            .collect()
    }
}

impl Authenticator for Hid {
    fn info(&self) -> Result<DeviceInfo> {
        let i = self.key.get_info().map_err(map_err)?;
        let opt = |n: &str| i.options.iter().find(|(k, _)| k == n).map(|(_, v)| *v);
        Ok(DeviceInfo {
            name: String::new(),
            hmac_secret: i.extensions.iter().any(|e| e == "hmac-secret"),
            pin_set: opt("clientPin") == Some(true),
        })
    }

    fn create(&self, pin: &str, challenge: &[u8]) -> Result<Vec<u8>> {
        use ctap_hid_fido2::fidokey::{
            CredentialExtension as Extension, MakeCredentialArgsBuilder,
        };
        let args = MakeCredentialArgsBuilder::new(RP_ID, challenge)
            .pin(pin)
            .extensions(&[Extension::HmacSecret(Some(true))])
            .build();
        let att = self.key.make_credential_with_args(&args).map_err(map_err)?;
        Ok(att.credential_descriptor.id)
    }

    fn hmac_secret(
        &self,
        credential: &[u8],
        salt: &[u8; 32],
        pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>> {
        use ctap_hid_fido2::fidokey::{AssertionExtension as Extension, GetAssertionArgsBuilder};
        // Prüfwert der Anfrage (clientDataHash); für hmac-secret ohne Bedeutung.
        let challenge =
            tresor::kdf::random_bytes::<32>().map_err(|e| Error::Device(e.to_string()))?;
        let args = GetAssertionArgsBuilder::new(RP_ID, challenge.as_ref())
            .pin(pin)
            .credential_id(credential)
            .extensions(&[Extension::HmacSecret(Some(*salt))])
            .build();
        let res = self.key.get_assertion_with_args(&args).map_err(|e| {
            let m = map_err(e);
            if m == Error::WrongPin(None) {
                Error::WrongPin(self.key.get_pin_retries().ok())
            } else {
                m
            }
        })?;
        res.into_iter()
            .flat_map(|a| a.extensions)
            .find_map(|e| match e {
                Extension::HmacSecret(Some(out)) => Some(Zeroizing::new(out)),
                _ => None,
            })
            .ok_or(Error::NoHmacSecret)
    }
}
