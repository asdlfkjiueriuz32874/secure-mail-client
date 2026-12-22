//! #193: Entwürfe aus dem IMAP-Entwurfsordner bearbeiten: Arbeitskopie,
//! Ersetzen per APPEND und UID EXPUNGE, Fehler, Wiederholung, Schutzpflicht,
//! Kontotrennung, Sperre. Nur synthetische Daten.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::openpgp::{keystore, pgpmime};
use mailkern::send::{self, Draft};
use mailkern::server_drafts::{self, Replace};
use mailkern::store::{self, Db, VaultDb};
use mailkern::tls::Trust;
use mailkern::{Error, drafts, imap, sync};
use testserver::imap::{Config, ImapServer, Misbehavior, Mode, Shared};
use testserver::{HOST, TestCa, random_secret};
use tresor::{KdfParams, Vault};

const ORDNER: &str = "Entwuerfe";

const ENTWURF: &str = concat!(
    "From: Alice <alice@example.org>\r\n",
    "To: \"Muster, Bob\" <bob@example.org>\r\n",
    "Cc: carol@example.org\r\n",
    "Bcc: geheim@example.org\r\n",
    "Subject: Angebot\r\n",
    "Message-ID: <alt@example.org>\r\n",
    "In-Reply-To: <frage@example.org>\r\n",
    "MIME-Version: 1.0\r\n",
    "Content-Type: multipart/mixed; boundary=\"g\"\r\n",
    "\r\n",
    "--g\r\n",
    "Content-Type: text/plain; charset=utf-8\r\n",
    "\r\n",
    "Erste Fassung\r\n",
    "--g\r\n",
    "Content-Type: text/plain\r\n",
    "Content-Disposition: attachment; filename=\"notiz.txt\"\r\n",
    "\r\n",
    "Anhanginhalt\r\n",
    "--g--\r\n",
);

struct Env {
    _tmp: tempfile::TempDir,
    vault: Arc<Vault>,
    ca: TestCa,
    user: String,
    password: String,
    store: Shared,
    server: ImapServer,
    account: Account,
}

async fn env(entwurf: &[u8]) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let vault = Arc::new(
        Vault::create(
            &tmp.path().join("t"),
            &random_secret(),
            KdfParams::RECOMMENDED,
        )
        .unwrap(),
    );
    let ca = TestCa::new("Test-CA Entwürfe");
    let store: Shared = Default::default();
    {
        let mut st = store.lock().unwrap();
        st.create(ORDNER, &["\\Drafts"]);
        st.create("Papierkorb", &["\\Trash"]);
        st.add(ORDNER, entwurf, &["\\Draft"]);
    }
    let user = "alice@example.org".to_string();
    let password = random_secret();
    let server = ImapServer::start(Config {
        mode: Mode::ImplicitTls,
        tls: ca.server_config(&[HOST]),
        user: user.clone(),
        password: password.clone(),
        misbehavior: Misbehavior::None,
        store: store.clone(),
    })
    .await;
    let db = VaultDb::new(vault.clone()).unwrap();
    let account = db.run(|c| account::create(c, neues_konto(&user))).unwrap();
    let e = Env {
        _tmp: tmp,
        vault,
        ca,
        user,
        password,
        store,
        server,
        account,
    };
    e.sync().await;
    e
}

fn neues_konto(user: &str) -> NewAccount {
    let s = |h: &str| Server {
        host: h.into(),
        port: 993,
        security: Security::Tls,
    };
    NewAccount {
        name: "Alice".into(),
        email: user.into(),
        username: user.into(),
        imap: s("imap.example.org"),
        smtp: s("smtp.example.org"),
    }
}

impl Env {
    fn db(&self) -> VaultDb {
        VaultDb::new(self.vault.clone()).unwrap()
    }

    async fn session(&self) -> imap::ImapSession {
        imap::connect(
            &Server {
                host: HOST.into(),
                port: self.server.port(),
                security: Security::Tls,
            },
            &self.user,
            &self.password,
            &Trust::Roots(vec![self.ca.root()]),
        )
        .await
        .unwrap()
    }

    async fn sync(&self) {
        let mut s = self.session().await;
        sync::sync_account(&mut s, &self.account.id, &self.db())
            .await
            .unwrap();
        let _ = s.logout().await;
    }

    /// Lokale ID der einzigen Nachricht im Entwurfsordner.
    fn message(&self) -> i64 {
        let f = self
            .db()
            .run(|c| store::local_folders(c, &self.account.id))
            .unwrap()
            .into_iter()
            .find(|f| f.name == ORDNER)
            .unwrap()
            .id;
        self.db()
            .run(|c| store::list_messages(c, &self.account.id, f, 0, 10))
            .unwrap()[0]
            .id
    }

    /// Arbeitskopie anlegen (wie der Befehl `edit_server_draft` ohne PGP).
    fn open(&self) -> i64 {
        let id = self.message();
        let (origin, raw) = self
            .db()
            .run(|c| server_drafts::source(c, &self.account.id, id))
            .unwrap();
        let imported = server_drafts::parse_draft(&raw).unwrap();
        self.db()
            .run(|c| server_drafts::import(c, &self.account.id, &origin, imported, false))
            .unwrap()
    }

    fn draft(&self, id: i64) -> drafts::StoredDraft {
        self.db()
            .run(|c| drafts::get(c, &self.account.id, id))
            .unwrap()
    }

    fn change(&self, id: i64, body: &str) {
        let mut d = self.draft(id).data;
        d.body = body.into();
        self.db()
            .run(|c| drafts::update(c, &self.account.id, id, &d))
            .unwrap();
    }

    fn prepare(&self, id: i64) -> (Replace, Vec<u8>) {
        let d = self.draft(id);
        let fresh = send::draft_message_id(&self.account).unwrap();
        let plan = self
            .db()
            .run(|c| server_drafts::prepare(c, &self.account.id, id, &fresh))
            .unwrap();
        let ids: Vec<i64> = d.attachments.iter().map(|a| a.id).collect();
        let attachments = self
            .db()
            .run(|c| drafts::load_attachments(c, &self.account.id, &ids))
            .unwrap();
        let raw = send::compose_server_draft(
            &self.account,
            Draft {
                to: vec![d.data.to.clone()],
                cc: vec![d.data.cc.clone()],
                bcc: vec![d.data.bcc.clone()],
                subject: d.data.subject,
                body: d.data.body,
                in_reply_to: d.meta.in_reply_to,
                references: d.meta.references,
                attachments,
                ..Default::default()
            },
            None,
            &plan.message_id,
            false,
        )
        .unwrap();
        (plan, raw)
    }

    async fn replace(&self, plan: &Replace, raw: &[u8]) -> mailkern::Result<()> {
        let mut s = self.session().await;
        let r = server_drafts::replace(&self.db(), &mut s, &self.account.id, plan, raw).await;
        let _ = s.logout().await;
        r
    }

    fn server(&self, folder: &str) -> Vec<String> {
        self.store
            .lock()
            .unwrap()
            .mailbox(folder)
            .messages
            .iter()
            .map(|m| String::from_utf8_lossy(&m.raw).into_owned())
            .collect()
    }
}

#[tokio::test]
async fn oeffnen_uebernimmt_alle_felder_und_legt_nur_eine_kopie_an() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    let d = e.draft(id);
    assert!(d.data.to.contains("bob@example.org") && d.data.to.contains("Muster, Bob"));
    assert_eq!(d.data.cc, "carol@example.org");
    assert_eq!(d.data.bcc, "geheim@example.org");
    assert_eq!(d.data.subject, "Angebot");
    assert_eq!(d.data.body.trim(), "Erste Fassung");
    assert_eq!(d.attachments.len(), 1);
    assert_eq!(d.attachments[0].name, "notiz.txt");
    assert_eq!(d.meta.in_reply_to.as_deref(), Some("<frage@example.org>"));
    assert!(d.server && !d.meta.protected);
    // Unverändert: keine zusätzliche Zeile unter „Entwürfe (lokal)“.
    let list = || e.db().run(|c| drafts::list(c, &e.account.id)).unwrap();
    assert!(list().is_empty());
    let msg = e.message();
    let (origin, _) = e
        .db()
        .run(|c| server_drafts::source(c, &e.account.id, msg))
        .unwrap();
    assert_eq!(
        e.db()
            .run(|c| server_drafts::find_copy(c, &e.account.id, &origin))
            .unwrap(),
        Some(id)
    );
    // Geändert: sichtbar und als Server-Entwurf gekennzeichnet.
    e.change(id, "Zweite Fassung");
    assert_eq!(list().len(), 1);
    assert!(list()[0].server);
}

#[tokio::test]
async fn speichern_ersetzt_die_alte_fassung_ohne_einfaches_expunge() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    let (plan, raw) = e.prepare(id);
    e.replace(&plan, &raw).await.unwrap();
    let server = e.server(ORDNER);
    assert_eq!(server.len(), 1);
    assert!(server[0].contains("Zweite Fassung"));
    assert!(server[0].contains("Bcc: geheim@example.org"));
    assert!(server[0].contains("notiz.txt"));
    assert!(server[0].contains("In-Reply-To: <frage@example.org>"));
    assert_eq!(e.store.lock().unwrap().plain_expunges, 0);
}

#[tokio::test]
async fn fehler_beim_append_laesst_das_original_und_wiederholung_ohne_duplikat() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    e.store.lock().unwrap().append_fails = true;
    let (plan, raw) = e.prepare(id);
    assert!(e.replace(&plan, &raw).await.is_err());
    assert_eq!(e.server(ORDNER), vec![ENTWURF.to_owned()]);
    e.store.lock().unwrap().append_fails = false;
    let (again, raw) = e.prepare(id);
    assert_eq!(again.message_id, plan.message_id);
    e.replace(&again, &raw).await.unwrap();
    // Antwort ging verloren, Auftrag wird wiederholt: weiterhin genau eine.
    e.replace(&again, &raw).await.unwrap();
    assert_eq!(e.server(ORDNER).len(), 1);
}

#[tokio::test]
async fn neuer_stand_nach_einem_versuch_entfernt_auch_die_aeltere_fassung() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    let (plan, raw) = e.prepare(id);
    // Erster Versuch: hochgeladen, aber das Entfernen kam nicht mehr an.
    e.store.lock().unwrap().add(ORDNER, &raw, &["\\Draft"]);
    e.change(id, "Dritte Fassung");
    let (next, raw) = e.prepare(id);
    assert_ne!(next.message_id, plan.message_id);
    assert_eq!(next.older, vec![plan.message_id]);
    e.replace(&next, &raw).await.unwrap();
    let server = e.server(ORDNER);
    assert_eq!(server.len(), 1);
    assert!(server[0].contains("Dritte Fassung"));
}

#[tokio::test]
async fn ohne_weg_zum_entfernen_wird_nichts_hochgeladen() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    {
        let mut st = e.store.lock().unwrap();
        st.no_uidplus = true;
        st.no_move = true;
    }
    let (plan, raw) = e.prepare(id);
    assert!(matches!(
        e.replace(&plan, &raw).await,
        Err(Error::DeleteUnsupported)
    ));
    assert_eq!(e.server(ORDNER).len(), 1);
}

#[tokio::test]
async fn ohne_uidplus_geht_die_alte_fassung_in_den_papierkorb() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    e.store.lock().unwrap().no_uidplus = true;
    let (plan, raw) = e.prepare(id);
    e.replace(&plan, &raw).await.unwrap();
    assert_eq!(e.server(ORDNER).len(), 1);
    assert_eq!(e.server("Papierkorb").len(), 1);
}

#[tokio::test]
async fn geaenderte_uidvalidity_und_sperre_veraendern_nichts() {
    let e = env(ENTWURF.as_bytes()).await;
    let id = e.open();
    e.change(id, "Zweite Fassung");
    let (plan, raw) = e.prepare(id);
    e.store.lock().unwrap().renumber(ORDNER);
    assert!(matches!(
        e.replace(&plan, &raw).await,
        Err(Error::UidValidityChanged)
    ));
    assert_eq!(e.server(ORDNER).len(), 1);

    let db = e.db();
    let mut s = e.session().await;
    e.vault.lock();
    assert!(
        server_drafts::replace(&db, &mut s, &e.account.id, &plan, &raw)
            .await
            .is_err()
    );
    assert_eq!(e.server(ORDNER).len(), 1);
}

#[tokio::test]
async fn fremdes_konto_und_anderer_ordner_sind_ausgeschlossen() {
    let e = env(ENTWURF.as_bytes()).await;
    let other = e
        .db()
        .run(|c| account::create(c, neues_konto("berta@example.org")))
        .unwrap();
    let msg = e.message();
    assert!(matches!(
        e.db().run(|c| server_drafts::source(c, &other.id, msg)),
        Err(Error::NotFound)
    ));
    let id = e.open();
    assert_eq!(
        e.db()
            .run(|c| server_drafts::link(c, &other.id, id))
            .unwrap(),
        None
    );
    e.store
        .lock()
        .unwrap()
        .add("INBOX", ENTWURF.as_bytes(), &[]);
    e.sync().await;
    let inbox = e
        .db()
        .run(|c| store::local_folders(c, &e.account.id))
        .unwrap()
        .into_iter()
        .find(|f| f.name == "INBOX")
        .unwrap()
        .id;
    let row = e
        .db()
        .run(|c| store::list_messages(c, &e.account.id, inbox, 0, 10))
        .unwrap()[0]
        .id;
    assert!(matches!(
        e.db().run(|c| server_drafts::source(c, &e.account.id, row)),
        Err(Error::InvalidInput(_))
    ));
}

#[tokio::test]
async fn verschluesselter_entwurf_verlaesst_den_kern_nur_verschluesselt() {
    let e = env(ENTWURF.as_bytes()).await;
    e.db()
        .run(|c| keystore::generate(c, &e.account.id, keystore::now()))
        .unwrap();
    let own = e
        .db()
        .run(|c| keystore::own_keys(c, &e.account.id, keystore::now()))
        .unwrap()
        .encrypt
        .unwrap();
    let id = send::draft_message_id(&e.account).unwrap();
    let raw = send::compose_server_draft(
        &e.account,
        Draft {
            bcc: vec!["geheim@example.org".into()],
            subject: "Streng intern".into(),
            body: "Geheimer Text".into(),
            ..Default::default()
        },
        Some(&own),
        &id,
        true,
    )
    .unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(pgpmime::is_encrypted(&raw));
    assert!(!text.contains("Geheimer Text") && !text.contains("Streng intern"));
    // Mit dem eigenen Schlüssel wieder vollständig lesbar.
    let secrets = e
        .db()
        .run(|c| keystore::secret_keys(c, &e.account.id))
        .unwrap();
    let opened = pgpmime::open(&raw, &secrets, &[]).unwrap();
    let mut i = server_drafts::parse_draft(&opened.content).unwrap();
    server_drafts::fill_from_outer(&mut i, &raw).unwrap();
    assert_eq!(i.data.bcc, "geheim@example.org");
    assert_eq!(i.data.subject, "Streng intern");
    assert_eq!(i.data.body.trim(), "Geheimer Text");
    let msg = e.message();
    let (origin, _) = e
        .db()
        .run(|c| server_drafts::source(c, &e.account.id, msg))
        .unwrap();
    let draft = e
        .db()
        .run(|c| server_drafts::import(c, &e.account.id, &origin, i, true))
        .unwrap();
    let d = e.draft(draft);
    assert!(d.meta.protected && d.data.encrypt);
}

#[tokio::test]
async fn antwort_auf_verschluesselte_nachricht_bleibt_geschuetzt() {
    let e = env(ENTWURF.as_bytes()).await;
    // Die beantwortete Nachricht ist lokal bekannt und war verschlüsselt.
    e.store.lock().unwrap().add(
        "INBOX",
        b"From: bob@example.org\r\nSubject: [...]\r\nMessage-ID: <frage@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"x\"\r\n\r\n--x\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--x\r\nContent-Type: application/octet-stream\r\n\r\nx\r\n--x--\r\n",
        &[],
    );
    e.sync().await;
    assert!(e.draft(e.open()).meta.protected);
}

#[test]
fn beschaedigte_eingaben_fuehren_nie_zum_absturz() {
    let base = ENTWURF.as_bytes();
    for cut in (0..base.len()).step_by(3) {
        let _ = server_drafts::parse_draft(&base[..cut]);
        let _ = server_drafts::parse_draft(&base[cut..]);
    }
    for seed in 0..200u32 {
        let mut b = base.to_vec();
        for k in 0..8u32 {
            let at = (seed.wrapping_mul(2_654_435_761).wrapping_add(k * 977)) as usize % b.len();
            b[at] = b[at].wrapping_add(seed as u8 | 1);
        }
        let _ = server_drafts::parse_draft(&b);
    }
    let many: Vec<String> = (0..150).map(|i| format!("a{i}@example.org")).collect();
    let raw = format!("To: {}\r\nSubject: x\r\n\r\ny", many.join(", "));
    assert!(server_drafts::parse_draft(raw.as_bytes()).is_err());
}
