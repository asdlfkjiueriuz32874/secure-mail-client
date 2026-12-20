//! Verschlüsselte Relay-Config (`smc-config.v4`, Client #169, Relay #24):
//! Schlüssel aus dem Relay-Token (HKDF-SHA256), XChaCha20-Poly1305. Der
//! Relay liefert den Block nur aus; nur der Client mit dem Token kann ihn
//! lesen. Seit #184 wird Klartext (`smc-config.v1`) nicht mehr angenommen.
//! Nur synthetische Daten; Tokens zur Laufzeit erzeugt (außer dem
//! Testvektor, siehe dort).

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use mailkern::Error;
use mailkern::autoconfig::{self, Fetched};
use mailkern::relay::{self, RelayConfig};
use mailkern::tls::Trust;
use testserver::http::{HttpServer, Reply};
use testserver::{HOST, TestCa};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    getrandom::fill(&mut v).unwrap();
    v
}

/// Token wie von `smc-relay token`: 32 Byte, Base64url ohne Padding.
fn token() -> String {
    B64.encode(random(32))
}

fn plain(pw: &str) -> String {
    format!(
        r#"{{"version":1,"accounts":[{{"id":"alice-mail","name":"Alice","email":"alice@example.org","username":"alice","password":"{pw}",
 "imap":{{"host":"imap.example.org","port":993,"security":"tls"}},"smtp":{{"host":"smtp.example.org","port":465,"security":"tls"}}}}],"dav":[]}}"#
    )
}

/// Verschlüsselt wie der Relay (`smc-relay seal`), für Tests.
fn seal_with(token: &str, plain: &[u8], salt: &[u8], nonce: &[u8]) -> String {
    let ikm = B64.decode(token).unwrap();
    // Schlüssel direkt aus HKDF in den Schlüsseltyp (kein fester Startwert).
    let mut key = chacha20poly1305::Key::default();
    hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), &ikm)
        .expand(b"smc-config.v4 key", key.as_mut_slice())
        .unwrap();
    let ct = chacha20poly1305::XChaCha20Poly1305::new(&key)
        .encrypt(
            chacha20poly1305::XNonce::from_slice(nonce),
            Payload {
                msg: plain,
                aad: b"smc-config.v4",
            },
        )
        .unwrap();
    envelope(salt, nonce, &ct)
}

fn envelope(salt: &[u8], nonce: &[u8], ct: &[u8]) -> String {
    format!(
        r#"{{"version":4,"encrypted":true,"alg":"hkdf-sha256+xchacha20poly1305","salt":"{}","nonce":"{}","ciphertext":"{}"}}"#,
        B64.encode(salt),
        B64.encode(nonce),
        B64.encode(ct)
    )
}

fn seal(token: &str, plain: &[u8]) -> String {
    seal_with(token, plain, &random(32), &random(24))
}

/// Testvektor aus dem Relay (internal/clientconfig/sealed_test.go). Token,
/// Salt und Nonce sind feste, offensichtlich synthetische Muster (Bytes
/// 0..31, 32..63, 64..87), kein echtes Token. Beweist, dass Relay (Go) und
/// Client (Rust) dasselbe Verfahren rechnen.
#[test]
fn testvektor_des_relays() {
    let tok = B64.encode((0u8..32).collect::<Vec<_>>());
    let salt: Vec<u8> = (32u8..64).collect();
    let nonce: Vec<u8> = (64u8..88).collect();
    let klartext = r#"{"version":1,"accounts":[{"id":"alice-mail","name":"Alice","email":"alice@example.org","username":"alice","password":"synthetisch","imap":{"host":"imap.example.org","port":993,"security":"tls"},"smtp":{"host":"smtp.example.org","port":465,"security":"tls"}}],"dav":[]}"#;
    let ct = B64.decode("7w-UugVvGcFmw-f8zMc6xIooA20F_mgkEMAi4UDHquSjLmjVN09Rtf4NZ-UABgkjVPnOO4Ot-TtM9ifWszpFnX37KrdiiS8fkMqNx4QUMBHN_RUfSHIJ7bj4R5dNB3qKbAD4uBFnC4i_ZYWwMrsCP9BJCrqb2aKnrTaS9ck65g-cSC6rmAAc03h8nrpxy430vprUvp0h7sFAl0ZBlnNpfrN1nB-QgwbBcxZysQ0mLfCOGPWxj5xrbfcBvTM_0uv5iPY8pRLa5OQnmu_ktCq4js82e8E2pPB-zTHHIPczRHkO4JMM687PwUIl6QrhvWyK0lLPhedPWbsaQSxR26eLphZhGErKmbYEm0mCxopKzPjw_r2a-L0s_JREdbI").unwrap();
    let data = envelope(&salt, &nonce, &ct);
    // Gleiches Ergebnis wie die eigene Verschlüsselung (Rust).
    assert_eq!(seal_with(&tok, klartext.as_bytes(), &salt, &nonce), data);
    let Fetched::Config(c) = autoconfig::parse_fetched(data.as_bytes(), &tok).unwrap() else {
        panic!("keine Config");
    };
    assert_eq!(c.accounts[0].password.as_str(), "synthetisch");
    assert!(autoconfig::is_sealed(data.as_bytes()));
}

#[tokio::test]
async fn abruf_ueber_relay_und_entschluesseln() {
    let ca = TestCa::new("Test-CA Relay-Config verschlüsselt");
    let server = HttpServer::start(ca.server_config(&[HOST])).await;
    let tok = token();
    let pw = testserver::random_secret();
    let body = seal(&tok, plain(&pw).as_bytes());
    assert!(!body.contains(&pw) && !body.contains("alice@example.org"));
    server.route("GET", "/v1/config", Reply::ok("application/json", body));
    let cfg = RelayConfig::new(
        &format!("wss://{HOST}:{}/v1/tunnel", server.port()),
        &tok,
        None,
        Trust::Roots(vec![ca.root()]),
    )
    .unwrap();
    let data = relay::fetch_config(&cfg).await.unwrap();
    let Fetched::Config(c) = autoconfig::parse_fetched(&data, cfg.token()).unwrap() else {
        panic!("keine Config");
    };
    assert_eq!(c.accounts[0].password.as_str(), pw);
    // Mit einem anderen Token: nichts.
    assert!(autoconfig::parse_fetched(&data, &token()).is_err());
}

/// #184 (angepasst mit Zustimmung von Andreas 2026-12-20; vorher
/// „übergangsweise Klartext“): Klartext-Config und unverschlüsselte
/// Wipe-Anweisung vom Relay werden abgelehnt, nichts wird übernommen oder
/// ausgeführt.
#[test]
fn klartext_und_wipe_unveraendert() {
    let tok = token();
    assert!(matches!(
        autoconfig::parse_fetched(plain("pw-a").as_bytes(), &tok),
        Err(Error::InvalidInput(_))
    ));
    assert!(!autoconfig::is_sealed(plain("pw-a").as_bytes()));
    assert!(matches!(
        autoconfig::parse_fetched(br#"{"version":2,"wipe":{"scope":"managed"}}"#, &tok),
        Err(Error::InvalidInput(_))
    ));
}

/// Missbrauchs- und Fehlerfälle: nie übernehmen, nie als Klartext deuten,
/// nie eine verschlüsselte Wipe-Anweisung ausführen.
#[test]
fn ungueltig_oder_fremd_wird_abgelehnt() {
    let tok = token();
    let ok = seal(&tok, plain("pw-b").as_bytes());
    assert!(autoconfig::parse_fetched(ok.as_bytes(), &tok).is_ok());
    let v: serde_json::Value = serde_json::from_str(&ok).unwrap();
    let ct = B64.decode(v["ciphertext"].as_str().unwrap()).unwrap();
    let mut kippe = ct.clone();
    kippe[ct.len() / 2] ^= 1;
    let gekippt = ok.replace(v["ciphertext"].as_str().unwrap(), &B64.encode(&kippe));
    let faelle: Vec<(&str, String)> = vec![
        ("fremdes token", ok.clone()),
        ("veränderter inhalt", gekippt),
        (
            "unbekanntes feld",
            ok.replace(r#""version":4"#, r#""version":4,"x":1"#),
        ),
        (
            "encrypted false",
            ok.replace(r#""encrypted":true"#, r#""encrypted":false"#),
        ),
        (
            "anderes verfahren",
            ok.replace("hkdf-sha256+xchacha20poly1305", "aes-gcm"),
        ),
        ("salt kurz", ok.replace(v["salt"].as_str().unwrap(), "AAAA")),
        (
            "nonce kurz",
            ok.replace(v["nonce"].as_str().unwrap(), "AAAA"),
        ),
        (
            "kein base64",
            ok.replace(v["ciphertext"].as_str().unwrap(), "***"),
        ),
        ("leer", ok.replace(v["ciphertext"].as_str().unwrap(), "")),
        ("zu groß", format!("{}{}", ok, " ".repeat(300 * 1024))),
        (
            "verschlüsselte wipe-anweisung",
            seal(&tok, br#"{"version":2,"wipe":{"scope":"all"}}"#),
        ),
        ("kein json im inneren", seal(&tok, b"kein json")),
    ];
    for (name, data) in faelle {
        let t = if name == "fremdes token" {
            token()
        } else {
            tok.clone()
        };
        let r = autoconfig::parse_fetched(data.as_bytes(), &t);
        assert!(matches!(r, Err(Error::InvalidInput(_))), "{name}: {r:?}");
    }
    // Ungültiges Token (falsches Format): Fehler, kein Absturz.
    for t in ["", "kurz", "!!!!", &B64.encode([0u8; 16])] {
        assert!(
            autoconfig::parse_fetched(ok.as_bytes(), t).is_err(),
            "{t:?}"
        );
    }
}
