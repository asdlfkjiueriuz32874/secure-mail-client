//! FIDO2 über USB/HID (`ctap-hid-fido2`), macOS und Linux.

use zeroize::Zeroizing;

use crate::{Authenticator, DeviceInfo, Error, RP_ID, Result, prf_salt};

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
        input: &[u8; 32],
        pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>> {
        let salt = prf_salt(input);
        use ctap_hid_fido2::fidokey::{AssertionExtension as Extension, GetAssertionArgsBuilder};
        // Prüfwert der Anfrage (clientDataHash); für hmac-secret ohne Bedeutung.
        let challenge =
            tresor::kdf::random_bytes::<32>().map_err(|e| Error::Device(e.to_string()))?;
        let args = GetAssertionArgsBuilder::new(RP_ID, challenge.as_ref())
            .pin(pin)
            .credential_id(credential)
            .extensions(&[Extension::HmacSecret(Some(salt))])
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
