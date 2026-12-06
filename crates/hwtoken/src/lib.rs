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
//! Salt: Der Tresor liefert eine Challenge; daraus wird ein PRF-Eingabewert
//! (SHA-256) und nach WebAuthn-PRF der eigentliche `hmac-secret`-Salt
//! (`SHA-256("WebAuthn PRF" || 0x00 || Eingabe)`). So liefert derselbe Token
//! auf allen Systemen dieselbe Antwort.
//!
//! - macOS/Linux: direkt über USB/HID ([`Hid`]); die PIN gibt der Nutzer in
//!   der App ein.
//! - Windows: über die Windows-WebAuthn-API (`webauthn.dll`, ohne
//!   Administratorrechte, ab Windows 11 22H2 bzw. API-Version 4). Windows
//!   zeigt eigene Dialoge für PIN und Berührung; `userVerification` ist
//!   `required`, ohne PIN geht es also nicht.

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
    /// Abgebrochen, falscher Token gewählt oder Zeit abgelaufen (Windows).
    Cancelled,
    /// Windows zu alt für hmac-secret über die WebAuthn-API.
    WindowsTooOld(u32),
    /// Sonstiger Fehler des Geräts (Text ohne Geheimnisse).
    Device(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NoDevice => f.write_str("Kein FIDO2-Token gefunden. Bitte den Token anstecken."),
            Error::Cancelled => f.write_str("Vorgang abgebrochen oder Zeit abgelaufen. Bitte erneut versuchen und den eingerichteten Token verwenden."),
            Error::WindowsTooOld(v) => write!(f, "Diese Windows-Version unterstützt hmac-secret nicht (WebAuthn-API {v}, nötig 4 ab Windows 11 22H2)."),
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

/// Zugriff auf ein FIDO2-Gerät (USB/HID, Windows-WebAuthn-API oder
/// nachgestellt).
pub trait Authenticator {
    fn info(&self) -> Result<DeviceInfo>;
    /// Neue Kennung mit `hmac-secret` anlegen (PIN, Berührung).
    fn create(&self, pin: &str, challenge: &[u8]) -> Result<Vec<u8>>;
    /// `hmac-secret` zum PRF-Eingabewert `input` (PIN, Berührung). Die
    /// Umrechnung in den Salt ([`prf_salt`]) macht die Implementierung bzw.
    /// Windows selbst.
    fn hmac_secret(
        &self,
        credential: &[u8],
        input: &[u8; 32],
        pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>>;
    /// PIN wird in der App eingegeben (sonst fragt das System selbst).
    fn pin_in_app(&self) -> bool {
        true
    }
}

fn check_pin(pin: &str) -> Result<()> {
    if pin.len() < PIN_MIN || pin.len() > PIN_MAX || pin.chars().any(char::is_control) {
        return Err(Error::PinInvalidFormat);
    }
    Ok(())
}

/// PRF-Eingabewert aus der gespeicherten Challenge.
pub fn salt_for(challenge: &[u8]) -> [u8; 32] {
    Sha256::digest(challenge).into()
}

/// WebAuthn-PRF: `hmac-secret`-Salt aus dem Eingabewert (wie Windows ihn
/// selbst berechnet).
pub fn prf_salt(input: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"WebAuthn PRF");
    h.update([0u8]);
    h.update(input);
    h.finalize().into()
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
    if dev.pin_in_app() {
        check_pin(pin)?;
    }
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
    if dev.pin_in_app() {
        check_pin(pin)?;
    }
    if req.kind != Kind::Fido2HmacSecret {
        return Err(Error::WrongToken);
    }
    let credential = from_hex(&req.device).ok_or(Error::WrongToken)?;
    dev.hmac_secret(&credential, &salt_for(&req.challenge), pin)
}

// ------------------------------------------------------------ Plattform

#[cfg(not(windows))]
mod hid;
#[cfg(not(windows))]
pub use hid::Hid;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::WebAuthn;

/// Angesteckte Geräte bzw. Hinweis, dass das System durch den Vorgang führt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    pub names: Vec<String>,
    /// Windows: Gerätewahl, PIN und Berührung in Systemdialogen.
    pub system_dialog: bool,
}

#[cfg(not(windows))]
pub fn presence() -> Presence {
    Presence {
        names: Hid::present(),
        system_dialog: false,
    }
}

#[cfg(windows)]
pub fn presence() -> Presence {
    Presence {
        names: Vec::new(),
        system_dialog: true,
    }
}

/// Gerät für einen Vorgang öffnen. `hwnd`: Fenster der App (Windows, für
/// die Systemdialoge), sonst ohne Bedeutung.
#[cfg(not(windows))]
pub fn open(_hwnd: Option<isize>) -> Result<Box<dyn Authenticator>> {
    Ok(Box::new(Hid::open()?))
}

#[cfg(windows)]
pub fn open(hwnd: Option<isize>) -> Result<Box<dyn Authenticator>> {
    Ok(Box::new(WebAuthn::new(hwnd)?))
}
