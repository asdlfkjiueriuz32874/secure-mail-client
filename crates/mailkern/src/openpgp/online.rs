//! Öffentliche Schlüssel online suchen und den eigenen veröffentlichen.
//!
//! - Suche nur auf ausdrückliche Aktion des Nutzers, nie automatisch:
//!   Jede Anfrage verrät dem angefragten Server die gesuchte Adresse.
//! - Quellen: Web Key Directory der Empfängerdomain (WKD, erweiterte und
//!   direkte Methode) und keys.openpgp.org (VKS-Schnittstelle).
//! - Nur HTTPS mit dem TLS-Profil des Clients ([`crate::tls`]), höchstens
//!   drei Weiterleitungen, nur zu HTTPS. Antworten höchstens
//!   [`super::keystore::MAX_IMPORT`] groß; Zeitlimit je Anfrage.
//! - Gefundene Schlüssel werden nie automatisch übernommen. Übernommen
//!   werden nur Zertifikate mit einer Benutzerkennung für die gesuchte
//!   Adresse, immer ohne private Teile.
//! - Veröffentlicht wird ausschließlich der öffentliche Teil des eigenen
//!   Schlüssels; keys.openpgp.org schickt danach eine Bestätigungsmail an die
//!   Adresse, erst dann ist sie über die Adresse auffindbar.

use std::collections::BTreeMap;
use std::time::Duration;

use openpgp::Cert;
use openpgp::cert::CertParser;
use openpgp::parse::Parse;
use openpgp::serialize::SerializeInto;
use openpgp::types::HashAlgorithm;
use sequoia_openpgp as openpgp;
use serde::{Deserialize, Serialize};

use super::keys::{self, KeyInfo};
use super::keystore::{self, MAX_IMPORT};
use crate::error::{Error, Result};
use crate::tls::{self, Trust};

/// Öffentlicher Schlüsselserver (Betreiber: keys.openpgp.org).
pub const KEYS_OPENPGP_ORG: &str = "https://keys.openpgp.org";
const TIMEOUT: Duration = Duration::from_secs(15);
/// Höchstzahl an Schlüsseln je Suche.
const MAX_FOUND: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// Web Key Directory der Domain der Adresse.
    Wkd,
    /// keys.openpgp.org.
    Keyserver,
}

/// Gefundener Schlüssel (nur öffentlicher Teil).
#[derive(Clone, Debug)]
pub struct Found {
    pub cert: Cert,
    pub info: KeyInfo,
    pub sources: Vec<Source>,
}

impl Found {
    /// Binäre Form ohne private Teile, zum Übernehmen in den Tresor.
    pub fn public_bytes(&self) -> Result<Vec<u8>> {
        self.cert
            .clone()
            .strip_secret_key_material()
            .to_vec()
            .map_err(|_| Error::InvalidKey("Schlüssel kann nicht gespeichert werden"))
    }
}

/// Stand der Veröffentlichung je Adresse (Antwort von keys.openpgp.org).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishStatus {
    pub fingerprint: String,
    /// Adresse → "unpublished" | "pending" | "published" | "revoked".
    pub addresses: BTreeMap<String, String>,
}

/// Geprüfte E-Mail-Adresse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub local: String,
    pub domain: String,
}

impl Address {
    pub fn parse(s: &str) -> Result<Address> {
        let bad = || Error::InvalidInput("E-Mail-Adresse ist ungültig");
        let s = s.trim();
        let (local, domain) = s.rsplit_once('@').ok_or_else(bad)?;
        let ok_local = !local.is_empty()
            && local.len() <= 64
            && local.is_ascii()
            && !local
                .chars()
                .any(|c| c.is_ascii_control() || " \"(),:;<>@[\\]/?#%".contains(c));
        let ok_domain = !domain.is_empty()
            && domain.len() <= 253
            && domain.contains('.')
            && domain.split('.').all(|l| {
                !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        if !ok_local || !ok_domain {
            return Err(bad());
        }
        Ok(Address {
            local: local.to_owned(),
            domain: domain.to_ascii_lowercase(),
        })
    }

    pub fn email(&self) -> String {
        format!("{}@{}", self.local, self.domain).to_lowercase()
    }
}

/// z-base-32 (RFC 6189 Abschn. 5.1.6), wie es WKD verlangt.
fn zbase32(data: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for &b in data {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            out.push(ALPHABET[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// WKD-Kennung: z-base-32 des SHA-1 des klein geschriebenen lokalen Teils.
/// SHA-1 dient hier nur als Suchschlüssel, nicht der Sicherheit.
pub fn wkd_hash(local: &str) -> Result<String> {
    let mut ctx = HashAlgorithm::SHA1
        .context()
        .map_err(|_| Error::Lookup)?
        .for_digest();
    ctx.update(local.to_lowercase().as_bytes());
    let digest = ctx.into_digest().map_err(|_| Error::Lookup)?;
    Ok(zbase32(&digest))
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// WKD-Adressen: erweiterte, dann direkte Methode.
pub fn wkd_urls(a: &Address, base: Option<&str>) -> Result<[String; 2]> {
    let hash = wkd_hash(&a.local)?;
    let l = percent(&a.local);
    let d = &a.domain;
    Ok(match base {
        Some(b) => [
            format!("{b}/.well-known/openpgpkey/{d}/hu/{hash}?l={l}"),
            format!("{b}/.well-known/openpgpkey/hu/{hash}?l={l}"),
        ],
        None => [
            format!("https://openpgpkey.{d}/.well-known/openpgpkey/{d}/hu/{hash}?l={l}"),
            format!("https://{d}/.well-known/openpgpkey/hu/{hash}?l={l}"),
        ],
    })
}

/// Zugang zu WKD und Schlüsselserver.
pub struct Directory {
    client: reqwest::Client,
    keyserver: String,
    /// Nur für Tests: alle WKD-Anfragen an diese Basis statt an die Domain.
    wkd_base: Option<String>,
}

impl Directory {
    pub fn new(trust: &Trust) -> Result<Directory> {
        Directory::with_endpoints(trust, KEYS_OPENPGP_ORG, None)
    }

    pub fn with_endpoints(
        trust: &Trust,
        keyserver: &str,
        wkd_base: Option<&str>,
    ) -> Result<Directory> {
        let tls = tls::client_config(trust)?;
        let client = crate::relay::http_builder(reqwest::Client::builder())?
            .tls_backend_preconfigured((*tls).clone())
            .https_only(true)
            .redirect(reqwest::redirect::Policy::limited(3))
            .timeout(TIMEOUT)
            .user_agent("SecureMailclient")
            .build()
            .map_err(|_| Error::Tls)?;
        Ok(Directory {
            client,
            keyserver: keyserver.trim_end_matches('/').to_owned(),
            wkd_base: wkd_base.map(|b| b.trim_end_matches('/').to_owned()),
        })
    }

    /// Lädt höchstens `MAX_IMPORT` Bytes. `Ok(None)` bei 404.
    async fn fetch(&self, req: reqwest::RequestBuilder) -> Result<Option<Vec<u8>>> {
        let mut resp = req.send().await.map_err(|_| Error::Lookup)?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(Error::Lookup);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| Error::Lookup)? {
            if body.len() + chunk.len() > MAX_IMPORT {
                return Err(Error::MessageTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Some(body))
    }

    /// Sucht Schlüssel für eine Adresse. Fehler einzelner Quellen werden
    /// übergangen, solange eine Quelle antwortet.
    pub async fn lookup(&self, email: &str) -> Result<Vec<Found>> {
        let a = Address::parse(email)?;
        let mut found: Vec<Found> = Vec::new();
        let mut answered = false;

        for url in wkd_urls(&a, self.wkd_base.as_deref())? {
            match self.fetch(self.client.get(&url)).await {
                Ok(Some(data)) => {
                    answered = true;
                    merge(&mut found, certs_for(&data, &a.email()), Source::Wkd);
                    break;
                }
                Ok(None) => answered = true,
                Err(_) => {}
            }
        }
        let url = format!("{}/vks/v1/by-email/{}", self.keyserver, percent(&a.email()));
        match self.fetch(self.client.get(&url)).await {
            Ok(Some(data)) => {
                answered = true;
                merge(&mut found, certs_for(&data, &a.email()), Source::Keyserver);
            }
            Ok(None) => answered = true,
            Err(_) => {}
        }
        if !answered {
            return Err(Error::Lookup);
        }
        found.truncate(MAX_FOUND);
        Ok(found)
    }

    /// Veröffentlicht den öffentlichen Teil von `cert` bei keys.openpgp.org
    /// und fordert für `addresses` die Bestätigungsmail an.
    pub async fn publish(&self, cert: &Cert, addresses: &[String]) -> Result<PublishStatus> {
        let public = cert.clone().strip_secret_key_material();
        let armored = public.armored().to_vec().map_err(|_| Error::Publish)?;
        let keytext = String::from_utf8(armored).map_err(|_| Error::Publish)?;

        #[derive(Deserialize)]
        struct Reply {
            key_fpr: String,
            status: BTreeMap<String, String>,
            token: String,
        }
        let upload: Reply = self
            .post_json("/vks/v1/upload", &serde_json::json!({ "keytext": keytext }))
            .await?;
        let wanted: Vec<String> = addresses
            .iter()
            .map(|a| a.trim().to_lowercase())
            .filter(|a| upload.status.get(a).is_some_and(|s| s == "unpublished"))
            .collect();
        let status = if wanted.is_empty() {
            upload.status
        } else {
            let r: Reply = self
                .post_json(
                    "/vks/v1/request-verify",
                    &serde_json::json!({
                        "token": upload.token,
                        "addresses": wanted,
                        "locale": ["de_DE", "de"],
                    }),
                )
                .await?;
            r.status
        };
        Ok(PublishStatus {
            fingerprint: upload.key_fpr.to_lowercase(),
            addresses: status,
        })
    }

    async fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T> {
        let data = self
            .fetch(
                self.client
                    .post(format!("{}{path}", self.keyserver))
                    .json(body),
            )
            .await
            .map_err(|_| Error::Publish)?
            .ok_or(Error::Publish)?;
        serde_json::from_slice(&data).map_err(|_| Error::Publish)
    }
}

/// Zertifikate aus einer Antwort, die eine Benutzerkennung für `email`
/// tragen; ohne private Teile.
pub fn certs_for(data: &[u8], email: &str) -> Vec<Cert> {
    let Ok(parser) = CertParser::from_bytes(data) else {
        return Vec::new();
    };
    parser
        .take(MAX_FOUND * 2)
        .filter_map(|c| c.ok())
        .map(|c| c.strip_secret_key_material())
        .filter(|c| {
            c.userids().any(|u| {
                keys::email_of(&String::from_utf8_lossy(u.userid().value()))
                    .is_some_and(|e| e == email)
            })
        })
        .collect()
}

fn merge(found: &mut Vec<Found>, certs: Vec<Cert>, source: Source) {
    let now = keystore::now();
    for cert in certs {
        match found
            .iter_mut()
            .find(|f| f.cert.fingerprint() == cert.fingerprint())
        {
            Some(f) => {
                if let Ok(m) = f.cert.clone().merge_public(cert) {
                    f.info = keys::evaluate(&m, now);
                    f.cert = m;
                }
                if !f.sources.contains(&source) {
                    f.sources.push(source);
                }
            }
            None => found.push(Found {
                info: keys::evaluate(&cert, now),
                cert,
                sources: vec![source],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wkd_kennung_nach_spezifikation() {
        // Beispiel aus draft-koch-openpgp-webkey-service, Abschn. 3.1.
        assert_eq!(
            wkd_hash("Joe.Doe").unwrap(),
            "iy9q119eutrkn8s1mk4r39qejnbu3n5q"
        );
        let a = Address::parse("Joe.Doe@Example.ORG").unwrap();
        let [adv, direct] = wkd_urls(&a, None).unwrap();
        assert_eq!(
            adv,
            "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        assert_eq!(
            direct,
            "https://example.org/.well-known/openpgpkey/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
    }

    #[test]
    fn adressen_werden_geprueft() {
        for bad in [
            "",
            "ohne-at",
            "a@b",
            "a b@example.org",
            "a@exa mple.org",
            "a@example.org/../x",
            "a/b@example.org",
            "a@-example.org",
            "ä@example.org",
            "a@example.org?x",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            Address::parse(" Alice.B+x@Example.org ").unwrap().email(),
            "alice.b+x@example.org"
        );
    }

    #[test]
    fn prozentkodierung() {
        assert_eq!(percent("a+b@c.d"), "a%2Bb%40c.d");
    }
}
