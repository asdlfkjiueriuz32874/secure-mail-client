//! OpenPGP-Nachrichten: entschlüsseln, Signaturen prüfen, verschlüsseln und
//! signieren (Sequoia-PGP, Streaming-API).
//!
//! Sicherheitsregeln:
//! - Entschlüsselter Inhalt wird erst freigegeben, wenn die gesamte Nachricht
//!   gelesen und ihre Integrität geprüft ist (MDC bzw. AEAD). Bei einem Fehler
//!   wird alles verworfen; es gibt keine Teilausgabe.
//! - Nachrichten ohne Integritätsschutz (SED) lehnt Sequoia ab.
//! - Entschlüsselt wird nur mit den privaten Schlüsseln des angefragten
//!   Kontos (Kontotrennung).
//! - Klartext liegt nur in `Zeroizing`-Puffern im Arbeitsspeicher.

use std::io::{Read, Write};

use openpgp::KeyHandle;
use openpgp::cert::prelude::*;
use openpgp::crypto::SessionKey;
use openpgp::packet::{PKESK, SKESK};
use openpgp::parse::Parse;
use openpgp::parse::stream::{
    DecryptionHelper, DecryptorBuilder, DetachedVerifierBuilder, MessageLayer, MessageStructure,
    VerificationError, VerificationHelper, VerifierBuilder,
};
use openpgp::serialize::stream::{Armorer, Encryptor, LiteralWriter, Message, Recipient, Signer};
use openpgp::types::{HashAlgorithm, SymmetricAlgorithm};
use sequoia_openpgp as openpgp;
use serde::Serialize;
use zeroize::Zeroizing;

use super::keys::{self, policy};
use crate::error::{Error, Result};

/// Größte entschlüsselte Nachricht.
pub const MAX_PLAINTEXT: usize = crate::mime::MAX_MESSAGE;

/// Ergebnis einer Signaturprüfung, für die Anzeige außerhalb des Inhalts.
// Felder der Varianten ebenfalls camelCase (`senderMatches`, #132).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum Signature {
    /// Gültig; `sender_matches`: Absenderadresse gehört zum Schlüssel.
    Good {
        fingerprint: String,
        signer: String,
        sender_matches: bool,
    },
    /// Signierender Schlüssel ist nicht bekannt.
    UnknownKey { issuer: String },
    /// Signatur passt nicht zum Inhalt oder Schlüssel ist nicht nutzbar.
    Bad { reason: String },
}

struct Helper<'a> {
    secrets: &'a [Cert],
    publics: &'a [Cert],
    signatures: Vec<Signature>,
    encrypted: bool,
}

impl Helper<'_> {
    fn new<'a>(secrets: &'a [Cert], publics: &'a [Cert]) -> Helper<'a> {
        Helper {
            secrets,
            publics,
            signatures: Vec::new(),
            encrypted: false,
        }
    }
}

fn signer_label(cert: &Cert, now: i64) -> (String, Vec<String>) {
    let info = keys::evaluate(cert, now);
    (
        info.user_ids
            .first()
            .cloned()
            .unwrap_or_else(|| info.fingerprint.clone()),
        info.emails,
    )
}

impl VerificationHelper for Helper<'_> {
    fn get_certs(&mut self, ids: &[KeyHandle]) -> openpgp::Result<Vec<Cert>> {
        Ok(self
            .publics
            .iter()
            .filter(|c| c.keys().key_handles(ids.iter()).next().is_some())
            .cloned()
            .collect())
    }

    fn check(&mut self, structure: MessageStructure) -> openpgp::Result<()> {
        let now = super::keystore::now();
        for layer in structure.into_iter() {
            match layer {
                MessageLayer::Encryption { .. } => self.encrypted = true,
                MessageLayer::Compression { .. } => {}
                MessageLayer::SignatureGroup { results } => {
                    for r in results {
                        self.signatures.push(match r {
                            Ok(good) => {
                                let cert = good.ka.cert();
                                let (signer, _) = signer_label(cert, now);
                                Signature::Good {
                                    fingerprint: cert.fingerprint().to_hex(),
                                    signer,
                                    sender_matches: false,
                                }
                            }
                            Err(VerificationError::MissingKey { sig }) => Signature::UnknownKey {
                                issuer: sig
                                    .get_issuers()
                                    .first()
                                    .map(|h| h.to_hex())
                                    .unwrap_or_else(|| "unbekannt".into()),
                            },
                            Err(VerificationError::BadSignature { .. }) => Signature::Bad {
                                reason: "Die Signatur passt nicht zum Inhalt.".into(),
                            },
                            Err(VerificationError::BadKey { .. }) | Err(VerificationError::UnboundKey { .. }) => {
                                Signature::Bad {
                                    reason: "Der signierende Schlüssel ist nicht gültig (widerrufen, abgelaufen oder unsicher).".into(),
                                }
                            }
                            Err(_) => Signature::Bad {
                                reason: "Die Signatur ist fehlerhaft.".into(),
                            },
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

impl DecryptionHelper for Helper<'_> {
    fn decrypt(
        &mut self,
        pkesks: &[PKESK],
        _skesks: &[SKESK],
        sym_algo: Option<SymmetricAlgorithm>,
        decrypt: &mut dyn FnMut(Option<SymmetricAlgorithm>, &SessionKey) -> bool,
    ) -> openpgp::Result<Option<Cert>> {
        // Nur Schlüssel ohne Passphrase (der Tresor schützt sie) und nur die
        // des angefragten Kontos. Auch abgelaufene Schlüssel dürfen alte
        // Nachrichten entschlüsseln.
        for pkesk in pkesks {
            for cert in self.secrets {
                let candidates = cert.keys().secret().filter(|ka| match pkesk.recipient() {
                    Some(r) => ka.key().key_handle().aliases(&r),
                    None => true, // Platzhalter-Empfänger: alle eigenen Schlüssel versuchen
                });
                for ka in candidates {
                    if !ka.key().has_unencrypted_secret() {
                        continue;
                    }
                    let Ok(mut pair) = ka.key().clone().into_keypair() else {
                        continue;
                    };
                    if pkesk
                        .decrypt(&mut pair, sym_algo)
                        .map(|(algo, sk)| decrypt(algo, &sk))
                        .unwrap_or(false)
                    {
                        return Ok(Some(cert.clone()));
                    }
                }
            }
        }
        Err(anyhow::anyhow!("kein passender Schlüssel"))
    }
}

/// Ergebnis des Entschlüsselns.
pub struct Decrypted {
    pub plaintext: Zeroizing<Vec<u8>>,
    pub signatures: Vec<Signature>,
}

/// Entschlüsselt eine OpenPGP-Nachricht (ASCII oder binär).
pub fn decrypt(ciphertext: &[u8], secrets: &[Cert], publics: &[Cert]) -> Result<Decrypted> {
    if secrets.is_empty() {
        return Err(Error::NoSecretKey);
    }
    let p = policy();
    let helper = Helper::new(secrets, publics);
    let mut d = DecryptorBuilder::from_bytes(ciphertext)
        .map_err(|_| Error::Decryption)?
        .with_policy(&p, None, helper)
        .map_err(|e| classify(&e))?;
    let mut out = Zeroizing::new(Vec::new());
    let r = (&mut d)
        .take(MAX_PLAINTEXT as u64 + 1)
        .read_to_end(&mut out);
    if r.is_err() || !d.message_processed() {
        // Integrität nicht bestätigt: nichts freigeben.
        out.iter_mut().for_each(|b| *b = 0);
        return Err(Error::Decryption);
    }
    if out.len() > MAX_PLAINTEXT {
        return Err(Error::MessageTooLarge);
    }
    let helper = d.into_helper();
    if !helper.encrypted {
        return Err(Error::Decryption);
    }
    Ok(Decrypted {
        plaintext: out,
        signatures: helper.signatures,
    })
}

fn classify(e: &anyhow::Error) -> Error {
    if e.to_string().contains("kein passender Schlüssel") {
        Error::NoSecretKey
    } else {
        Error::Decryption
    }
}

/// Prüft eine Inline-Klartextsignatur (`-----BEGIN PGP SIGNED MESSAGE-----`,
/// RFC 9580 Abschn. 7) und liefert den signierten Text. Ohne gültige
/// Struktur: kein Text, Signatur „fehlerhaft“.
pub fn verify_cleartext(
    armored: &[u8],
    publics: &[Cert],
) -> (Option<Zeroizing<Vec<u8>>>, Vec<Signature>) {
    let bad = || {
        vec![Signature::Bad {
            reason: "Die Signatur ist fehlerhaft.".into(),
        }]
    };
    let p = policy();
    let helper = Helper::new(&[], publics);
    let mut v =
        match VerifierBuilder::from_bytes(armored).and_then(|b| b.with_policy(&p, None, helper)) {
            Ok(v) => v,
            Err(_) => return (None, bad()),
        };
    let mut out = Zeroizing::new(Vec::new());
    let ok = (&mut v)
        .take(MAX_PLAINTEXT as u64 + 1)
        .read_to_end(&mut out)
        .is_ok()
        && out.len() <= MAX_PLAINTEXT
        && v.message_processed();
    let sigs = v.into_helper().signatures;
    if !ok {
        return (None, bad());
    }
    (Some(out), if sigs.is_empty() { bad() } else { sigs })
}

/// Prüft eine abgetrennte Signatur über `data`.
pub fn verify_detached(data: &[u8], signature: &[u8], publics: &[Cert]) -> Vec<Signature> {
    let p = policy();
    let helper = Helper::new(&[], publics);
    let mut v = match DetachedVerifierBuilder::from_bytes(signature)
        .and_then(|b| b.with_policy(&p, None, helper))
    {
        Ok(v) => v,
        Err(_) => {
            return vec![Signature::Bad {
                reason: "Die Signatur ist fehlerhaft.".into(),
            }];
        }
    };
    let _ = v.verify_bytes(data);
    let sigs = v.into_helper().signatures;
    if sigs.is_empty() {
        vec![Signature::Bad {
            reason: "Die Signatur ist fehlerhaft.".into(),
        }]
    } else {
        sigs
    }
}

/// Markiert gültige Signaturen, deren Schlüssel die Absenderadresse trägt.
pub fn match_sender(sigs: &mut [Signature], sender_email: Option<&str>, publics: &[Cert]) {
    let now = super::keystore::now();
    let sender = sender_email.map(|s| s.trim().to_lowercase());
    for s in sigs {
        if let Signature::Good {
            fingerprint,
            sender_matches,
            ..
        } = s
        {
            let emails = publics
                .iter()
                .find(|c| c.fingerprint().to_hex() == *fingerprint)
                .map(|c| signer_label(c, now).1)
                .unwrap_or_default();
            *sender_matches = sender.as_ref().is_some_and(|e| emails.contains(e));
        }
    }
}

/// Verschlüsselt `data` für alle `recipients` (jeweils alle gültigen
/// Verschlüsselungsunterschlüssel) und signiert optional mit `signer`.
/// Ergebnis ist ASCII-Armor.
pub fn encrypt(data: &[u8], recipients: &[Cert], signer: Option<&Cert>) -> Result<Vec<u8>> {
    let p = policy();
    let mut keys = Vec::new();
    for cert in recipients {
        let vc = cert
            .with_policy(&p, None)
            .map_err(|_| Error::RecipientKey)?;
        let mut found = false;
        for ka in vc
            .keys()
            .supported()
            .alive()
            .revoked(false)
            .for_transport_encryption()
        {
            if keys::algorithm(ka.key().pk_algo(), ka.key().mpis())
                .1
                .is_ok()
            {
                keys.push(Recipient::from(ka));
                found = true;
            }
        }
        if !found {
            return Err(Error::RecipientKey);
        }
    }
    let mut out = Vec::new();
    {
        let m = Message::new(&mut out);
        let m = Armorer::new(m).build().map_err(|_| Error::Encryption)?;
        let m = Encryptor::for_recipients(m, keys)
            .build()
            .map_err(|_| Error::Encryption)?;
        let m = match signer {
            Some(cert) => {
                let ka = cert
                    .keys()
                    .with_policy(&p, None)
                    .supported()
                    .alive()
                    .revoked(false)
                    .for_signing()
                    .secret()
                    .next()
                    .ok_or(Error::NoSecretKey)?;
                let pair = ka
                    .key()
                    .clone()
                    .into_keypair()
                    .map_err(|_| Error::NoSecretKey)?;
                // Absichtlicher Empfänger (Intended Recipient) gegen
                // Weiterleitungsangriffe.
                let mut s = Signer::new(m, pair)
                    .and_then(|s| s.hash_algo(HashAlgorithm::SHA512))
                    .map_err(|_| Error::Encryption)?;
                for r in recipients {
                    s = s.add_intended_recipient(r);
                }
                s.build().map_err(|_| Error::Encryption)?
            }
            None => m,
        };
        let mut lit = LiteralWriter::new(m)
            .build()
            .map_err(|_| Error::Encryption)?;
        lit.write_all(data).map_err(|_| Error::Encryption)?;
        lit.finalize().map_err(|_| Error::Encryption)?;
    }
    Ok(out)
}

/// Erzeugt eine abgetrennte Signatur (ASCII-Armor) über `data`.
pub fn sign_detached(data: &[u8], signer: &Cert) -> Result<Vec<u8>> {
    let p = policy();
    let ka = signer
        .keys()
        .with_policy(&p, None)
        .supported()
        .alive()
        .revoked(false)
        .for_signing()
        .secret()
        .next()
        .ok_or(Error::NoSecretKey)?;
    let pair = ka
        .key()
        .clone()
        .into_keypair()
        .map_err(|_| Error::NoSecretKey)?;
    let mut out = Vec::new();
    {
        let m = Message::new(&mut out);
        let m = Armorer::new(m)
            .kind(openpgp::armor::Kind::Signature)
            .build()
            .map_err(|_| Error::Encryption)?;
        let mut s = Signer::new(m, pair)
            .and_then(|s| s.hash_algo(HashAlgorithm::SHA512))
            .map_err(|_| Error::Encryption)?
            .detached()
            .build()
            .map_err(|_| Error::Encryption)?;
        s.write_all(data).map_err(|_| Error::Encryption)?;
        s.finalize().map_err(|_| Error::Encryption)?;
    }
    Ok(out)
}
