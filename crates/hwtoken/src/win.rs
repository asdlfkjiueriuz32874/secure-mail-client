//! FIDO2 über die Windows-WebAuthn-API (`webauthn.dll`).
//!
//! Seit Windows 10 1903 sperrt Windows den direkten Zugriff auf FIDO-Geräte
//! für Programme ohne Administratorrechte; erlaubt ist nur diese API. Windows
//! zeigt dabei eigene Dialoge (Gerät wählen, PIN, Berührung). Wir verlangen
//! `userVerification = required`: ohne PIN keine Antwort.
//!
//! `hmac-secret` gibt es in der API ab Version 4 (Windows 11 22H2):
//! Eingabewerte in `pHmacSecretSaltValues` werden von Windows nach WebAuthn-PRF
//! in den Salt umgerechnet (siehe [`crate::prf_salt`]), die Antwort steht in
//! `WEBAUTHN_ASSERTION::pHmacSecret`.
//!
//! Alle `unsafe`-Blöcke dieses Crates stehen hier. Sicherheitsannahmen je
//! Block als `SAFETY`-Kommentar.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Networking::WindowsWebServices::*;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::{BOOL, HRESULT, HSTRING, PCWSTR};
use zeroize::Zeroizing;

use crate::{Authenticator, DeviceInfo, Error, RP_ID, Result};

/// Mindestversion der API für `hmac-secret` (Assertion v3, Optionen v6).
const MIN_API: u32 = WEBAUTHN_API_VERSION_4;
const TIMEOUT_MS: u32 = 120_000;
const MAX_CREDENTIAL: usize = 1024;

pub struct WebAuthn {
    hwnd: HWND,
}

impl WebAuthn {
    /// `hwnd`: Hauptfenster der App (Dialoge erscheinen davor); sonst das
    /// Vordergrundfenster.
    pub fn new(hwnd: Option<isize>) -> Result<WebAuthn> {
        // SAFETY: Reine Abfrage ohne Parameter; die Funktion ist ab Windows 10
        // 1903 vorhanden (ältere Systeme liefern beim Laden der DLL-Funktion
        // einen Fehler, den windows-rs über den Import auflöst).
        let v = unsafe { WebAuthNGetApiVersionNumber() };
        if v < MIN_API {
            return Err(Error::WindowsTooOld(v));
        }
        let hwnd = match hwnd {
            Some(h) if h != 0 => HWND(h as *mut c_void),
            // SAFETY: Keine Parameter, liefert ein Fensterhandle oder null.
            _ => unsafe { GetForegroundWindow() },
        };
        Ok(WebAuthn { hwnd })
    }
}

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Fehlername der API („NotAllowedError“ …) einordnen.
fn map_err(e: windows::core::Error) -> Error {
    let hr: HRESULT = e.code();
    // SAFETY: Liefert einen Zeiger auf eine statische, nullterminierte
    // Zeichenkette der DLL (wird nicht freigegeben) oder null.
    let name = unsafe {
        let p = WebAuthNGetErrorName(hr);
        if p.is_null() {
            String::new()
        } else {
            p.to_string().unwrap_or_default()
        }
    };
    match name.as_str() {
        "NotAllowedError" | "AbortError" => Error::Cancelled,
        "NotSupportedError" => Error::NoHmacSecret,
        "InvalidStateError" => Error::Device("Token bereits eingerichtet".into()),
        "" => Error::Device(format!("{hr:?}")),
        n => Error::Device(n.chars().take(60).collect()),
    }
}

/// `clientDataJSON`: Inhalt für die App ohne Bedeutung (kein Server prüft
/// ihn); Windows bildet daraus den Hash für den Token.
fn client_data(kind: &str, challenge: &[u8]) -> Vec<u8> {
    let c: String = challenge.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        r#"{{"type":"{kind}","challenge":"{c}","origin":"https://{RP_ID}","crossOrigin":false}}"#
    )
    .into_bytes()
}

impl Authenticator for WebAuthn {
    fn info(&self) -> Result<DeviceInfo> {
        // Windows wählt das Gerät im Dialog; PIN und hmac-secret prüft der
        // Vorgang selbst (userVerification required, Antwort ohne
        // hmac-secret → Fehler).
        Ok(DeviceInfo {
            name: String::new(),
            hmac_secret: true,
            pin_set: true,
        })
    }

    fn pin_in_app(&self) -> bool {
        false
    }

    fn create(&self, _pin: &str, challenge: &[u8]) -> Result<Vec<u8>> {
        let rp_id = wide(RP_ID);
        let rp_name = wide("Secure Mailclient");
        let user_name = wide("tresor");
        let user_display = wide("Secure Mailclient – Tresor");
        let mut user_id = [0u8; 16];
        user_id.copy_from_slice(&challenge[..16]);
        let rp = WEBAUTHN_RP_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_RP_ENTITY_INFORMATION_CURRENT_VERSION,
            pwszId: PCWSTR(rp_id.as_ptr()),
            pwszName: PCWSTR(rp_name.as_ptr()),
            pwszIcon: PCWSTR::null(),
        };
        let user = WEBAUTHN_USER_ENTITY_INFORMATION {
            dwVersion: WEBAUTHN_USER_ENTITY_INFORMATION_CURRENT_VERSION,
            cbId: user_id.len() as u32,
            pbId: user_id.as_mut_ptr(),
            pwszName: PCWSTR(user_name.as_ptr()),
            pwszIcon: PCWSTR::null(),
            pwszDisplayName: PCWSTR(user_display.as_ptr()),
        };
        let mut alg = [WEBAUTHN_COSE_CREDENTIAL_PARAMETER {
            dwVersion: WEBAUTHN_COSE_CREDENTIAL_PARAMETER_CURRENT_VERSION,
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
            lAlg: WEBAUTHN_COSE_ALGORITHM_ECDSA_P256_WITH_SHA256,
        }];
        let params = WEBAUTHN_COSE_CREDENTIAL_PARAMETERS {
            cCredentialParameters: alg.len() as u32,
            pCredentialParameters: alg.as_mut_ptr(),
        };
        let mut json = client_data("webauthn.create", challenge);
        let client = WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: json.len() as u32,
            pbClientDataJSON: json.as_mut_ptr(),
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        };
        let mut enable = BOOL::from(true);
        let mut ext = [WEBAUTHN_EXTENSION {
            pwszExtensionIdentifier: WEBAUTHN_EXTENSIONS_IDENTIFIER_HMAC_SECRET,
            cbExtension: std::mem::size_of::<BOOL>() as u32,
            pvExtension: (&mut enable as *mut BOOL).cast::<c_void>(),
        }];
        let opts = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
            // Version 4 = API 3: alle hier gesetzten Felder sind enthalten.
            dwVersion: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_VERSION_4,
            dwTimeoutMilliseconds: TIMEOUT_MS,
            Extensions: WEBAUTHN_EXTENSIONS {
                cExtensions: ext.len() as u32,
                pExtensions: ext.as_mut_ptr(),
            },
            dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
            bRequireResidentKey: BOOL::from(false),
            dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
            dwAttestationConveyancePreference: WEBAUTHN_ATTESTATION_CONVEYANCE_PREFERENCE_NONE,
            ..Default::default()
        };
        // SAFETY: Alle Zeiger zeigen auf lokale Werte (HSTRING, Arrays,
        // Strukturen), die bis zum Ende dieses Blocks leben; Windows liest sie
        // nur während des Aufrufs. Die Antwort gehört der DLL und wird nach
        // dem Kopieren der Kennung mit WebAuthNFreeCredentialAttestation
        // freigegeben; die Länge kommt aus derselben Struktur und wird vor
        // dem Lesen begrenzt.
        unsafe {
            let att = WebAuthNAuthenticatorMakeCredential(
                self.hwnd,
                &rp,
                &user,
                &params,
                &client,
                Some(&opts),
            )
            .map_err(map_err)?;
            if att.is_null() {
                return Err(Error::Device("keine Antwort".into()));
            }
            let a = &*att;
            let len = a.cbCredentialId as usize;
            let id = if a.pbCredentialId.is_null() || len == 0 || len > MAX_CREDENTIAL {
                None
            } else {
                Some(std::slice::from_raw_parts(a.pbCredentialId, len).to_vec())
            };
            WebAuthNFreeCredentialAttestation(Some(att));
            id.ok_or_else(|| Error::Device("unerwartete Kennung".into()))
        }
    }

    fn hmac_secret(
        &self,
        credential: &[u8],
        input: &[u8; 32],
        _pin: &str,
    ) -> Result<Zeroizing<[u8; 32]>> {
        if credential.is_empty() || credential.len() > MAX_CREDENTIAL {
            return Err(Error::WrongToken);
        }
        let rp_id = wide(RP_ID);
        let mut cred_id = credential.to_vec();
        let mut cred = [WEBAUTHN_CREDENTIAL {
            dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
            cbId: cred_id.len() as u32,
            pbId: cred_id.as_mut_ptr(),
            pwszCredentialType: WEBAUTHN_CREDENTIAL_TYPE_PUBLIC_KEY,
        }];
        let mut prf = *input;
        let mut salt = WEBAUTHN_HMAC_SECRET_SALT {
            cbFirst: prf.len() as u32,
            pbFirst: prf.as_mut_ptr(),
            cbSecond: 0,
            pbSecond: std::ptr::null_mut(),
        };
        let mut values = WEBAUTHN_HMAC_SECRET_SALT_VALUES {
            pGlobalHmacSalt: &mut salt,
            cCredWithHmacSecretSaltList: 0,
            pCredWithHmacSecretSaltList: std::ptr::null_mut(),
        };
        let mut challenge = [0u8; 32];
        challenge.copy_from_slice(&crate::salt_for(input));
        let mut json = client_data("webauthn.get", &challenge);
        let client = WEBAUTHN_CLIENT_DATA {
            dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
            cbClientDataJSON: json.len() as u32,
            pbClientDataJSON: json.as_mut_ptr(),
            pwszHashAlgId: WEBAUTHN_HASH_ALGORITHM_SHA_256,
        };
        let opts = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
            // Version 6 = API 4: enthält pHmacSecretSaltValues.
            dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6,
            dwTimeoutMilliseconds: TIMEOUT_MS,
            CredentialList: WEBAUTHN_CREDENTIALS {
                cCredentials: cred.len() as u32,
                pCredentials: cred.as_mut_ptr(),
            },
            dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
            dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_REQUIRED,
            // Kein WEBAUTHN_AUTHENTICATOR_HMAC_SECRET_VALUES_FLAG: Windows
            // rechnet die Eingabe nach WebAuthn-PRF um (wie hid.rs).
            dwFlags: 0,
            pHmacSecretSaltValues: &mut values,
            ..Default::default()
        };
        // SAFETY: Zeiger auf lokale Werte, gültig während des Aufrufs (siehe
        // create). Die Antwort gehört der DLL: pHmacSecret wird nur gelesen,
        // wenn die Strukturversion das Feld enthält (≥ 3) und es nicht null
        // ist; genau 32 Byte werden kopiert, danach WebAuthNFreeAssertion.
        let out = unsafe {
            let a = WebAuthNAuthenticatorGetAssertion(self.hwnd, &rp_id, &client, Some(&opts))
                .map_err(map_err)?;
            if a.is_null() {
                return Err(Error::Device("keine Antwort".into()));
            }
            let r = &*a;
            let mut out = Zeroizing::new([0u8; 32]);
            let ok = r.dwVersion >= WEBAUTHN_ASSERTION_VERSION_3
                && !r.pHmacSecret.is_null()
                && (*r.pHmacSecret).cbFirst as usize == out.len()
                && !(*r.pHmacSecret).pbFirst.is_null();
            if ok {
                out.copy_from_slice(std::slice::from_raw_parts((*r.pHmacSecret).pbFirst, 32));
            }
            WebAuthNFreeAssertion(a);
            if !ok {
                return Err(Error::NoHmacSecret);
            }
            out
        };
        Ok(out)
    }
}
