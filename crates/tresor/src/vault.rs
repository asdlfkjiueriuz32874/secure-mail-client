//! Der Tresor: verschlüsselte SQLCipher-Datenbank mit Sperrlogik.
//!
//! Zustände: gesperrt (kein Schlüssel im Speicher) oder entsperrt (offene
//! Datenbankverbindung; SQLCipher hält den Schlüssel). Beim Sperren wird die
//! Verbindung geschlossen; SQLCipher löscht dabei seinen Schlüsselspeicher.
//!
//! Laufende Operationen: Jede Operation läuft über [`Vault::with_conn`] und
//! erhält einen [`OpGuard`]. [`Vault::lock`] setzt zuerst ein Sperr-Signal,
//! sodass keine neue Operation mehr startet und lange Operationen über
//! [`OpGuard::check`] abbrechen können, und wartet dann, bis die laufende
//! Operation beendet ist. Abgebrochene Transaktionen werden zurückgerollt.
//!
//! Sperre vor Entsperren (#175): Jede Sperre erhöht die Sperrgeneration.
//! Eine Entsperrung merkt sich die Generation bei ihrem Start und installiert
//! ihre Verbindung nur, wenn seitdem nicht gesperrt wurde; sonst schließt sie
//! die Verbindung wieder und meldet [`Error::UnlockCancelled`]. Laufende
//! Entsperrungen sind über [`Vault::unlock_pending`] sichtbar, damit der
//! Sperr-Wächter Ruhezustand und Systemsperre auch dann umsetzt.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use zeroize::Zeroizing;

use crate::autolock;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::header::{Header, ROTATION_FILE, hex_encode};
use crate::kdf::{self, KEY_LEN, KdfParams};

pub const DB_FILE: &str = "daten.db";
pub const MIN_PASSWORD_CHARS: usize = 12;

const SCHEMA_VERSION: i64 = 26;
const SETTING_AUTO_LOCK: &str = "auto_lock_minutes";
/// Generation des Datenschlüssels in der Datenbank (#176).
const SETTING_GENERATION: &str = "vault_generation";

/// Wird an jede Operation übergeben; meldet, ob gesperrt werden soll.
pub struct OpGuard<'a> {
    locking: &'a AtomicBool,
    session: u64,
}

impl OpGuard<'_> {
    /// Gibt [`Error::Locked`] zurück, sobald eine Sperre angefordert wurde.
    /// Lange Operationen rufen das regelmäßig auf.
    pub fn check(&self) -> Result<()> {
        if self.locking.load(Ordering::SeqCst) {
            Err(Error::Locked)
        } else {
            Ok(())
        }
    }

    /// Kennung der Sitzung, in der die Operation gestartet wurde. Ergebnisse
    /// werden nur übernommen, wenn [`Vault::is_current_session`] sie bestätigt.
    pub fn session(&self) -> u64 {
        self.session
    }
}

pub struct Vault {
    dir: PathBuf,
    kdf: KdfParams,
    conn: Mutex<Option<Connection>>,
    locking: AtomicBool,
    /// Zählt Entsperr-Sitzungen. Jede Sperre beendet die aktuelle Sitzung;
    /// Ergebnisse aus einer alten Sitzung werden verworfen.
    session: AtomicU64,
    /// Zählt Sperranforderungen (auch im gesperrten Zustand, #175).
    lock_gen: AtomicU64,
    /// Laufende Entsperrungen (Schlüsselableitung, Datenbank öffnen).
    pending_unlocks: AtomicUsize,
    #[cfg(feature = "test-hooks")]
    hook: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Nur für Tests: Abbruch der Schlüsselerneuerung nach Stufe 1–3.
    #[cfg(feature = "test-hooks")]
    rotation_fault: Mutex<Option<u8>>,
}

/// Zählt eine laufende Entsperrung, auch bei Fehlern und Abbruch.
struct Pending<'a>(&'a AtomicUsize);

impl<'a> Pending<'a> {
    fn start(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Pending(n)
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Vault {
    /// Gibt es in `dir` bereits einen Tresor?
    pub fn exists(dir: &Path) -> bool {
        dir.join(crate::header::HEADER_FILE).exists()
    }

    /// Legt einen neuen Tresor an und gibt ihn entsperrt zurück.
    pub fn create(dir: &Path, password: &str, kdf: KdfParams) -> Result<Vault> {
        check_password(password)?;
        if Self::exists(dir) || dir.join(DB_FILE).exists() {
            return Err(Error::AlreadyExists);
        }
        fsutil::create_private_dir(dir)?;

        let dek = kdf::random_bytes::<KEY_LEN>()?;
        let header = Header::seal(password.as_bytes(), &dek, kdf)?;

        // Datenbank zuerst anlegen; die Kopfdatei markiert den Tresor erst
        // als vorhanden, wenn alles geklappt hat.
        let _ = fsutil::exclude_from_search(dir);
        let conn = open_db(&dir.join(DB_FILE), &dek, true)?;
        drop(dek);
        header.store(dir)?;

        Ok(Vault {
            dir: dir.to_owned(),
            kdf,
            conn: Mutex::new(Some(conn)),
            locking: AtomicBool::new(false),
            session: AtomicU64::new(1),
            lock_gen: AtomicU64::new(0),
            pending_unlocks: AtomicUsize::new(0),
            #[cfg(feature = "test-hooks")]
            hook: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            rotation_fault: Mutex::new(None),
        })
    }

    /// Öffnet einen vorhandenen Tresor im gesperrten Zustand.
    pub fn open(dir: &Path) -> Result<Vault> {
        let header = Header::load(dir)?;
        // Ältere Tresore nachträglich von der Systemsuche ausnehmen.
        let _ = fsutil::exclude_from_search(dir);
        Ok(Vault {
            dir: dir.to_owned(),
            kdf: header.kdf,
            conn: Mutex::new(None),
            locking: AtomicBool::new(false),
            session: AtomicU64::new(0),
            lock_gen: AtomicU64::new(0),
            pending_unlocks: AtomicUsize::new(0),
            #[cfg(feature = "test-hooks")]
            hook: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            rotation_fault: Mutex::new(None),
        })
    }

    /// „Master-Passwort vergessen“: löscht den Tresor endgültig. Zuerst die
    /// Kopfdatei mit dem verpackten Datenschlüssel – ohne sie ist die
    /// Datenbank nicht mehr lesbar –, dann Datenbank und SQLite-Begleitdateien.
    /// Es werden nur diese bekannten Dateien entfernt, nie ganze Ordner.
    /// Der Aufrufer sperrt vorher und verwirft alle Verweise auf den Tresor.
    pub fn reset(dir: &Path) -> Result<()> {
        let header = dir.join(crate::header::HEADER_FILE);
        let mut files = vec![
            header.clone(),
            dir.join(format!("{}.neu", crate::header::HEADER_FILE)),
            dir.join(ROTATION_FILE),
        ];
        for suffix in ["", "-wal", "-shm", "-journal"] {
            files.push(dir.join(format!("{DB_FILE}{suffix}")));
        }
        for f in files {
            match std::fs::remove_file(&f) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Aktuelle Sitzung, falls entsperrt.
    pub fn current_session(&self) -> Option<u64> {
        let st = self.state();
        st.as_ref().map(|_| self.session.load(Ordering::SeqCst))
    }

    /// Gehört `session` zur aktuell entsperrten Sitzung? Für Ergebnisse von
    /// Aufträgen, die außerhalb von [`Vault::with_conn`] laufen (Netzwerk,
    /// Prüfungen): nach einer Sperre ist die Antwort immer `false`, auch
    /// nach erneutem Entsperren.
    pub fn is_current_session(&self, session: u64) -> bool {
        self.current_session() == Some(session)
    }

    pub fn is_unlocked(&self) -> bool {
        self.state().is_some()
    }

    /// Entsperrt den Tresor. Bei falschem Passwort bleibt er gesperrt.
    pub fn unlock(&self, password: &str) -> Result<()> {
        self.unlock_session(password).map(|_| ())
    }

    /// Wie [`Vault::unlock`]; liefert die Sitzung, in der entsperrt wurde.
    /// Wird währenddessen gesperrt, bleibt der Tresor gesperrt
    /// ([`Error::UnlockCancelled`], #175).
    pub fn unlock_session(&self, password: &str) -> Result<u64> {
        if let Some(s) = self.current_session() {
            return Ok(s);
        }
        let started = self.lock_gen.load(Ordering::SeqCst);
        let _pending = Pending::start(&self.pending_unlocks);
        // Schlüsselableitung außerhalb der Sperre, damit `lock` nicht wartet.
        let header = Header::load(&self.dir)?;
        let rotation = Header::load_rotation(&self.dir)?;
        let current = header.open(password.as_bytes());
        self.run_hook();
        let path = self.dir.join(DB_FILE);
        // Normalfall: gültige Kopfdatei öffnet die Datenbank. Eine liegen
        // gebliebene, nicht angewendete Erneuerung wird verworfen (#176).
        let opened = match &current {
            Ok(dek) => match open_db(&path, dek, false) {
                Ok(conn) => {
                    check_generation(&conn, header.generation)?;
                    if rotation.is_some() {
                        Header::discard_rotation(&self.dir)?;
                    }
                    Some(conn)
                }
                Err(Error::CorruptHeader) if rotation.is_some() => None,
                Err(e) => return Err(e),
            },
            Err(Error::WrongPassword) if rotation.is_some() => None,
            Err(_) => None,
        };
        let conn = match opened {
            Some(conn) => conn,
            None => {
                // Unterbrochene Erneuerung nach dem Neuverschlüsseln:
                // mit der neuen Kopfdatei vollenden.
                let Some(next) = rotation else {
                    return Err(current.err().unwrap_or(Error::CorruptHeader));
                };
                let dek = next.open(password.as_bytes())?;
                let conn = open_db(&path, &dek, false)?;
                let db_gen = db_generation(&conn)?;
                if db_gen + 1 != next.generation && db_gen != next.generation {
                    return Err(Error::CorruptHeader);
                }
                set_db_generation(&conn, next.generation)?;
                Header::commit_rotation(&self.dir)?;
                conn
            }
        };
        drop(current);
        self.install(conn, started)
    }

    /// Übernimmt eine geöffnete Verbindung, falls seit `started` nicht gesperrt
    /// wurde; sonst wird sie geschlossen. Prüfung und Übernahme geschehen
    /// unter dem Verbindungs-Mutex, [`Vault::lock`] erhöht die Generation
    /// davor: eine Sperre geht nie verloren.
    fn install(&self, conn: Connection, started: u64) -> Result<u64> {
        let mut st = self.state();
        if self.lock_gen.load(Ordering::SeqCst) != started {
            drop(st);
            let _ = conn.close();
            return Err(Error::UnlockCancelled);
        }
        if st.is_none() {
            *st = Some(conn);
            self.session.fetch_add(1, Ordering::SeqCst);
        } else {
            let _ = conn.close();
        }
        Ok(self.session.load(Ordering::SeqCst))
    }

    /// Läuft gerade eine Entsperrung (#175)?
    pub fn unlock_pending(&self) -> bool {
        self.pending_unlocks.load(Ordering::SeqCst) > 0
    }

    /// Nur für Tests (Feature `test-hooks`): läuft in jeder Entsperrung nach
    /// der Schlüsselableitung bzw. Token-Antwort, vor dem Installieren.
    #[cfg(feature = "test-hooks")]
    pub fn set_unlock_hook(&self, f: Option<std::sync::Arc<dyn Fn() + Send + Sync>>) {
        *self.hook.lock().unwrap_or_else(|e| e.into_inner()) = f;
    }

    fn run_hook(&self) {
        #[cfg(feature = "test-hooks")]
        {
            let f = self.hook.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(f) = f {
                f();
            }
        }
    }

    /// Sperrt den Tresor: neue Operationen werden abgewiesen, die laufende
    /// wird abgewartet, danach wird die Verbindung geschlossen. Eine gerade
    /// laufende Entsperrung wird verworfen (#175).
    pub fn lock(&self) {
        self.lock_gen.fetch_add(1, Ordering::SeqCst);
        self.locking.store(true, Ordering::SeqCst);
        {
            let mut st = self.state();
            if let Some(conn) = st.take() {
                // Sitzung beenden, bevor die Verbindung geschlossen wird.
                self.session.fetch_add(1, Ordering::SeqCst);
                // Fehler beim Schließen ändern nichts: die Verbindung ist weg.
                let _ = conn.close();
            }
        }
        self.locking.store(false, Ordering::SeqCst);
    }

    /// Führt eine Operation auf der entsperrten Datenbank aus.
    pub fn with_conn<R>(
        &self,
        f: impl FnOnce(&mut Connection, &OpGuard<'_>) -> Result<R>,
    ) -> Result<R> {
        if self.locking.load(Ordering::SeqCst) {
            return Err(Error::Locked);
        }
        let mut st = self.state();
        let conn = st.as_mut().ok_or(Error::Locked)?;
        let guard = OpGuard {
            locking: &self.locking,
            session: self.session.load(Ordering::SeqCst),
        };
        guard.check()?;
        f(conn, &guard)
    }

    /// Führt `f` nur aus, solange `session` die entsperrte Sitzung ist, und
    /// hält dabei den Verbindungs-Mutex: eine Sperre wartet, bis `f` fertig
    /// ist, und kann nicht zwischen Prüfung und Ausführung fallen (#182).
    /// Für kurze Seiteneffekte mit Klartext außerhalb der Datenbank
    /// (Systemmeldungen, Übergabe fertiger Dateien). Sonst [`Error::Locked`].
    pub fn while_session<R>(&self, session: u64, f: impl FnOnce() -> R) -> Result<R> {
        self.with_conn(|_, g| {
            if g.session() != session {
                return Err(Error::Locked);
            }
            Ok(f())
        })
    }

    /// Ändert das Master-Passwort. Die Daten werden nicht neu verschlüsselt,
    /// nur der Datenschlüssel wird neu verpackt.
    pub fn change_password(&self, old: &str, new: &str) -> Result<()> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        check_password(new)?;
        let header = Header::load(&self.dir)?;
        let dek = header.open(old.as_bytes())?;
        // Hardware-Token-Faktoren verpacken denselben DEK und bleiben gültig.
        let next = Header::seal_with(
            new.as_bytes(),
            &dek,
            self.kdf,
            header.generation,
            header.factors,
        )?;
        next.store(&self.dir)
    }

    // ------------------------------------------------ Hardware-Token-Faktoren

    /// Prüft das Master-Passwort, ohne etwas zu ändern.
    pub fn verify_password(&self, password: &str) -> Result<()> {
        Header::load(&self.dir)?
            .open(password.as_bytes())
            .map(|_| ())
    }

    /// Eingerichtete Faktoren (ohne Schlüsselmaterial). Auch gesperrt lesbar,
    /// damit der Entsperr-Dialog die Wahl anbieten kann.
    pub fn factors(&self) -> Result<Vec<crate::factor::Info>> {
        Ok(Header::load(&self.dir)?
            .factors
            .iter()
            .map(crate::factor::Factor::info)
            .collect())
    }

    /// Challenge eines Faktors für den Entsperr-Vorgang.
    pub fn factor_request(&self, id: &str) -> Result<crate::factor::Request> {
        Header::load(&self.dir)?
            .factors
            .iter()
            .find(|f| f.id == id)
            .ok_or(Error::WrongToken)?
            .request()
    }

    /// Neue Challenge für die rollierende Challenge eines Faktors (#177).
    pub fn factor_roll_request(&self, id: &str) -> Result<crate::factor::Request> {
        Header::load(&self.dir)?
            .factors
            .iter()
            .find(|f| f.id == id)
            .ok_or(Error::WrongToken)?
            .roll_request()
    }

    /// Richtet einen Faktor ein. Nur entsperrt und mit Master-Passwort.
    /// `respond` fragt das Gerät nach der Antwort auf die Challenge.
    pub fn add_factor(
        &self,
        password: &str,
        req: &crate::factor::Request,
        label: &str,
        response: &[u8],
    ) -> Result<crate::factor::Info> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        let mut header = Header::load(&self.dir)?;
        let dek = header.open(password.as_bytes())?;
        if header.factors.len() >= crate::factor::MAX_FACTORS {
            return Err(Error::InvalidValue("Höchstens 8 Hardware-Token"));
        }
        if header
            .factors
            .iter()
            .any(|f| f.device == req.device && f.slot == req.slot && f.kind == req.kind)
        {
            return Err(Error::InvalidValue("Dieser Token ist bereits eingerichtet"));
        }
        let f =
            crate::factor::Factor::seal_for(req, label, response, &dek, Some(header.generation))?;
        // Probe: die Antwort entpackt den DEK wieder.
        f.open(response)?;
        let info = f.info();
        header.factors.push(f);
        // Die Faktorliste gehört zu den authentifizierten Daten (#176).
        header.rewrap(password.as_bytes(), &dek)?;
        header.store(&self.dir)?;
        Ok(info)
    }

    /// Entfernt einen Faktor. Nur entsperrt und mit Master-Passwort.
    pub fn remove_factor(&self, password: &str, id: &str) -> Result<()> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        let mut header = Header::load(&self.dir)?;
        let dek = header.open(password.as_bytes())?;
        let before = header.factors.len();
        header.factors.retain(|f| f.id != id);
        if header.factors.len() == before {
            return Err(Error::WrongToken);
        }
        header.rewrap(password.as_bytes(), &dek)?;
        header.store(&self.dir)
    }

    /// Rollierende Challenge (#177): Nach dem Entsperren mit `id` verpackt
    /// der Tresor den DEK mit der Antwort auf eine neue Challenge
    /// (`next`, aus [`crate::factor::Factor::roll_request`]). Die bisherige
    /// Antwort `current` beweist erneut den Besitz. Danach öffnet nur noch
    /// die Antwort auf `next` die Kopfdatei. Scheitert etwas, bleibt die
    /// bisherige Challenge gültig. Nur entsperrt.
    pub fn roll_factor(
        &self,
        id: &str,
        current: &[u8],
        next: &crate::factor::Request,
        next_response: &[u8],
    ) -> Result<()> {
        if !self.is_unlocked() {
            return Err(Error::Locked);
        }
        let mut header = Header::load(&self.dir)?;
        let pos = header
            .factors
            .iter()
            .position(|f| f.id == id)
            .ok_or(Error::WrongToken)?;
        let old = &header.factors[pos];
        if next.id != old.id || next.device != old.device || next.kind != old.kind {
            return Err(Error::WrongToken);
        }
        let dek = old.open(current)?;
        let f = crate::factor::Factor::seal_for(
            next,
            &old.label,
            next_response,
            &dek,
            Some(header.generation),
        )?;
        // Probe vor dem Schreiben: die neue Antwort entpackt denselben DEK.
        if *f.open(next_response)? != *dek {
            return Err(Error::WrongToken);
        }
        header.factors[pos] = f;
        header.store(&self.dir)
    }

    /// Erneuert den Datenschlüssel (#176), z. B. bei Verdacht auf Abfluss
    /// von Passwort, Kopfdatei oder Token-Antwort: neuer DEK, Datenbank mit
    /// SQLCipher neu verschlüsselt (`PRAGMA rekey`), alle Hardware-Token
    /// entfernt (neu einrichten), Generation erhöht. Mit `new_password`
    /// zugleich Passwortwechsel. Alte Kopfdateien, alte Passwörter und
    /// frühere Token-Antworten öffnen die aktuelle Datenbank danach nicht.
    ///
    /// Absturzsicher in Stufen, ohne Klartext außerhalb der Datenbank:
    /// 1. nächste Kopfdatei als [`ROTATION_FILE`] schreiben,
    /// 2. Datenbank neu verschlüsseln (SQLCipher, atomar),
    /// 3. Generation in der Datenbank setzen, 4. Kopfdatei umbenennen.
    ///
    /// Bricht es ab, vollendet bzw. verwirft das nächste Entsperren mit dem
    /// Master-Passwort den Vorgang ([`Vault::unlock_session`]). Nur
    /// entsperrt; die Verbindung bleibt danach mit dem neuen Schlüssel offen.
    pub fn rotate_key(&self, password: &str, new_password: Option<&str>) -> Result<()> {
        if let Some(n) = new_password {
            check_password(n)?;
        }
        let next_password = new_password.unwrap_or(password);
        self.with_conn(|conn, _| {
            let header = Header::load(&self.dir)?;
            header.open(password.as_bytes())?;
            let generation = header.generation + 1;
            let dek = kdf::random_bytes::<KEY_LEN>()?;
            let next = Header::seal_with(
                next_password.as_bytes(),
                &dek,
                self.kdf,
                generation,
                Vec::new(),
            )?;
            next.store_as(&self.dir, ROTATION_FILE)?;
            self.rotation_fault(1)?;
            rekey(conn, &dek)?;
            self.rotation_fault(2)?;
            set_db_generation(conn, generation)?;
            self.rotation_fault(3)?;
            Header::commit_rotation(&self.dir)
        })
    }

    /// Nur für Tests: simulierten Abbruch nach Stufe `stage` setzen.
    #[cfg(feature = "test-hooks")]
    pub fn set_rotation_fault(&self, stage: Option<u8>) {
        *self
            .rotation_fault
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = stage;
    }

    fn rotation_fault(&self, _stage: u8) -> Result<()> {
        #[cfg(feature = "test-hooks")]
        if *self
            .rotation_fault
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            == Some(_stage)
        {
            return Err(Error::InvalidValue("simulierter Abbruch"));
        }
        Ok(())
    }

    /// Entsperrt mit der Antwort eines Hardware-Tokens.
    pub fn unlock_with_factor(&self, id: &str, response: &[u8]) -> Result<()> {
        self.unlock_with_factor_session(id, response).map(|_| ())
    }

    /// Wie [`Vault::unlock_with_factor`]; liefert die Sitzung (#175).
    pub fn unlock_with_factor_session(&self, id: &str, response: &[u8]) -> Result<u64> {
        let started = self.lock_gen.load(Ordering::SeqCst);
        let _pending = Pending::start(&self.pending_unlocks);
        let header = Header::load(&self.dir)?;
        let f = header
            .factors
            .iter()
            .find(|f| f.id == id)
            .ok_or(Error::WrongToken)?;
        let dek = f.open(response)?;
        self.run_hook();
        let conn = match open_db(&self.dir.join(DB_FILE), &dek, false) {
            Ok(c) => c,
            // Unterbrochene Schlüsselerneuerung: nur das Passwort vollendet sie.
            Err(Error::CorruptHeader) if self.dir.join(ROTATION_FILE).exists() => {
                return Err(Error::RotationPending);
            }
            Err(e) => return Err(e),
        };
        drop(dek);
        check_generation(&conn, header.generation)?;
        self.install(conn, started)
    }

    /// Sperrzeit bei Inaktivität in Minuten (Standard 15).
    pub fn auto_lock_minutes(&self) -> Result<u32> {
        self.with_conn(|c, _| {
            let v: Option<String> = c
                .query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    [SETTING_AUTO_LOCK],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(v.and_then(|s| s.parse().ok())
                .filter(|m| autolock::valid_minutes(*m))
                .unwrap_or(autolock::DEFAULT_MINUTES))
        })
    }

    pub fn set_auto_lock_minutes(&self, minutes: u32) -> Result<()> {
        if !autolock::valid_minutes(minutes) {
            return Err(Error::InvalidValue(
                "Sperrzeit muss zwischen 1 und 1440 Minuten liegen",
            ));
        }
        self.with_conn(|c, _| {
            c.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![SETTING_AUTO_LOCK, minutes.to_string()],
            )?;
            Ok(())
        })
    }

    fn state(&self) -> MutexGuard<'_, Option<Connection>> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.lock();
    }
}

/// Generation der Datenbank (fehlt: 0).
fn db_generation(conn: &Connection) -> Result<u64> {
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SETTING_GENERATION],
            |r| r.get(0),
        )
        .optional()?;
    match v {
        None => Ok(0),
        Some(v) => v.parse().map_err(|_| Error::CorruptHeader),
    }
}

fn set_db_generation(conn: &Connection, generation: u64) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![SETTING_GENERATION, generation.to_string()],
    )?;
    Ok(())
}

/// Eine Kopfdatei mit kleinerer Generation als die Datenbank ist veraltet
/// (zurückgespielt) und wird abgelehnt (#176).
fn check_generation(conn: &Connection, header_generation: u64) -> Result<()> {
    if db_generation(conn)? > header_generation {
        return Err(Error::StaleHeader);
    }
    Ok(())
}

/// Verschlüsselt die Datenbank mit `dek` neu (SQLCipher `PRAGMA rekey`).
/// Im WAL-Modus zuerst zurückschreiben; SQLCipher führt die
/// Neuverschlüsselung als eine Transaktion aus.
fn rekey(conn: &Connection, dek: &[u8; KEY_LEN]) -> Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    let sql = Zeroizing::new(format!("PRAGMA rekey = \"x'{}'\";", hex_encode(dek)));
    conn.execute_batch(&sql)?;
    // Probe: Lesen mit dem neuen Schlüssel.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    Ok(())
}

fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(Error::WeakPassword("mindestens 12 Zeichen"));
    }
    Ok(())
}

/// Öffnet die SQLCipher-Datenbank mit dem Rohschlüssel und prüft ihn.
fn open_db(path: &Path, dek: &[u8; KEY_LEN], create: bool) -> Result<Connection> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
        // Datei mit eingeschränkten Rechten vorbelegen.
        fsutil::create_private_file(path)?;
    } else if !path.exists() {
        return Err(Error::NotFound);
    }
    let conn = Connection::open_with_flags(path, flags)?;

    // Sicherstellen, dass wirklich SQLCipher gelinkt ist.
    let cipher_version: Option<String> = conn
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .optional()?;
    if cipher_version.as_deref().unwrap_or("").is_empty() {
        return Err(Error::InvalidValue("SQLCipher nicht verfügbar"));
    }

    // #180: Speicherschutz vor dem ersten Schlüssel (prozessweit, lässt sich
    // danach nicht mehr abschalten) und prüfen, dass er wirkt.
    conn.execute_batch("PRAGMA cipher_memory_security = ON;")?;
    let memsec: String = conn.query_row("PRAGMA cipher_memory_security", [], |r| {
        r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            _ => String::new(),
        })
    })?;
    if memsec.trim() != "1" {
        return Err(Error::InvalidValue(
            "Speicherschutz von SQLCipher nicht aktiv",
        ));
    }

    let key_sql = Zeroizing::new(format!("PRAGMA key = \"x'{}'\";", hex_encode(dek)));
    conn.execute_batch(&key_sql)?;
    drop(key_sql);

    // Erster Lesezugriff prüft den Schlüssel (vor allem anderen, #176:
    // ein falscher Schlüssel meldet sich immer als `CorruptHeader`).
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::NotADatabase => {
            Error::CorruptHeader
        }
        other => Error::Database(other),
    })?;

    conn.execute_batch(
        "PRAGMA secure_delete = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA foreign_keys = ON;",
    )?;
    // WAL (#145): Schreiben ohne fsync je Änderung, Lesen wartet nicht auf
    // Schreiben. Die WAL-Datei ist wie die Datenbank seitenweise
    // verschlüsselt (SQLCipher); `-shm` enthält nur Verwaltungsdaten. Beim
    // Schließen (Sperre) wird zurückgeschrieben und beides gelöscht.
    // `synchronous = NORMAL` ist im WAL-Modus sicher vor Beschädigung; nach
    // einem Stromausfall können die letzten Änderungen fehlen.
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::InvalidValue("WAL-Modus nicht verfügbar"));
    }
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA journal_size_limit = 67108864;",
    )?;

    migrate(&conn)?;
    // Statistik für den Planer bei Bedarf auffrischen (Tabellen wachsen
    // nach dem Anlegen stark; begrenzte Analyse, kein voller Durchlauf).
    conn.execute_batch("PRAGMA optimize = 0x10002;")?;
    Ok(conn)
}

/// Schrittweise Schema-Migrationen. Jede läuft in einer Transaktion.
const MIGRATIONS: &[&str] = &[
    // 1: Einstellungen
    "CREATE TABLE IF NOT EXISTS settings (
         key   TEXT PRIMARY KEY,
         value TEXT NOT NULL
     );",
    // 2: Konten (Zugangsdaten liegen im Schlüsselbund, nicht hier)
    "CREATE TABLE accounts (
         id            TEXT PRIMARY KEY,
         name          TEXT NOT NULL,
         email         TEXT NOT NULL,
         username      TEXT NOT NULL,
         imap_host     TEXT NOT NULL,
         imap_port     INTEGER NOT NULL CHECK (imap_port BETWEEN 1 AND 65535),
         imap_security TEXT NOT NULL CHECK (imap_security IN ('tls', 'starttls')),
         smtp_host     TEXT NOT NULL,
         smtp_port     INTEGER NOT NULL CHECK (smtp_port BETWEEN 1 AND 65535),
         smtp_security TEXT NOT NULL CHECK (smtp_security IN ('tls', 'starttls')),
         created       INTEGER NOT NULL DEFAULT (unixepoch())
     );",
    // 3: Ordner und Nachrichten. Jede Zeile trägt ihr Konto; Trigger stellen
    // sicher, dass Nachricht und Ordner zum selben Konto gehören.
    "CREATE TABLE folders (
         id          INTEGER PRIMARY KEY,
         account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         name        TEXT NOT NULL,
         delimiter   TEXT,
         special_use TEXT CHECK (special_use IN ('inbox','sent','drafts','trash','junk','archive')),
         selectable  INTEGER NOT NULL DEFAULT 1,
         uidvalidity INTEGER,
         uidnext     INTEGER,
         UNIQUE (account_id, name),
         UNIQUE (id, account_id)
     );
     CREATE TABLE messages (
         id              INTEGER PRIMARY KEY,
         account_id      TEXT NOT NULL,
         folder_id       INTEGER NOT NULL,
         uid             INTEGER NOT NULL,
         flags           TEXT NOT NULL DEFAULT '',
         size            INTEGER NOT NULL,
         internal_date   INTEGER,
         date            INTEGER,
         subject         TEXT NOT NULL DEFAULT '',
         from_addr       TEXT NOT NULL DEFAULT '',
         to_addrs        TEXT NOT NULL DEFAULT '',
         message_id      TEXT,
         has_attachments INTEGER NOT NULL DEFAULT 0,
         raw             BLOB,
         state           TEXT NOT NULL CHECK (state IN ('ok','too_large','unparsable')),
         UNIQUE (folder_id, uid),
         FOREIGN KEY (folder_id, account_id) REFERENCES folders(id, account_id) ON DELETE CASCADE
     );
     CREATE INDEX messages_folder_date ON messages(folder_id, date DESC, uid DESC);",
    // 4: Postausgang. SMTP-Annahme (status) und Ablage in „Gesendet“
    // (sent_copy) werden getrennt festgehalten (Konzept Kap. 5).
    "CREATE TABLE outbox (
         id         INTEGER PRIMARY KEY,
         account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         raw        BLOB NOT NULL,
         env_from   TEXT NOT NULL,
         env_to     TEXT NOT NULL,
         subject    TEXT NOT NULL,
         status     TEXT NOT NULL CHECK (status IN ('queued','sending','accepted','unclear','rejected')),
         sent_copy  INTEGER NOT NULL DEFAULT 0,
         error      TEXT,
         created    INTEGER NOT NULL DEFAULT (unixepoch()),
         updated    INTEGER NOT NULL DEFAULT (unixepoch())
     );",
    // 5: OpenPGP-Schlüssel. Private Schlüssel gehören zu genau einem Konto
    // und liegen ohne eigene Passphrase hier (der Tresor schützt sie).
    "CREATE TABLE pgp_keys (
         fingerprint TEXT PRIMARY KEY CHECK (length(fingerprint) IN (40, 64)),
         account_id  TEXT REFERENCES accounts(id) ON DELETE CASCADE,
         secret      INTEGER NOT NULL CHECK (secret IN (0, 1)),
         data        BLOB NOT NULL,
         imported    INTEGER NOT NULL DEFAULT (unixepoch()),
         CHECK (secret = 0 OR account_id IS NOT NULL)
     );
     CREATE TABLE pgp_key_emails (
         fingerprint TEXT NOT NULL REFERENCES pgp_keys(fingerprint) ON DELETE CASCADE,
         email       TEXT NOT NULL,
         PRIMARY KEY (fingerprint, email)
     );
     CREATE INDEX pgp_key_emails_email ON pgp_key_emails(email);",
    // 6: Entwürfe, nur lokal im Tresor. `protected`: Antwort auf eine
    // verschlüsselte Nachricht; wird nur vom Kern gesetzt und nie gelöscht.
    "CREATE TABLE drafts (
         id          INTEGER PRIMARY KEY,
         account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         to_addrs    TEXT NOT NULL DEFAULT '',
         cc_addrs    TEXT NOT NULL DEFAULT '',
         bcc_addrs   TEXT NOT NULL DEFAULT '',
         subject     TEXT NOT NULL DEFAULT '',
         body        TEXT NOT NULL DEFAULT '',
         encrypt     INTEGER NOT NULL DEFAULT 1 CHECK (encrypt IN (0, 1)),
         sign        INTEGER NOT NULL DEFAULT 1 CHECK (sign IN (0, 1)),
         reply_to    INTEGER,
         protected   INTEGER NOT NULL DEFAULT 0 CHECK (protected IN (0, 1)),
         in_reply_to TEXT,
         refs        TEXT NOT NULL DEFAULT '',
         created     INTEGER NOT NULL DEFAULT (unixepoch()),
         updated     INTEGER NOT NULL DEFAULT (unixepoch())
     );
     CREATE INDEX drafts_account ON drafts(account_id, updated DESC);",
    // 7: Vorschauzeile für die Nachrichtenliste. NULL = noch nicht berechnet
    // (ältere Nachrichten; wird beim Anzeigen nachgeholt). Verschlüsselte
    // Nachrichten haben nie eine Vorschau.
    "ALTER TABLE messages ADD COLUMN preview TEXT;
     ALTER TABLE messages ADD COLUMN encrypted INTEGER NOT NULL DEFAULT 0 CHECK (encrypted IN (0, 1));",
    // 8: Lokale Volltextsuche (FTS5) im Tresor. Inhalte verschlüsselter
    // Nachrichten werden nie indiziert (nur Absender und Empfänger).
    // `indexed`: 0 = noch nicht im Index (wird nachgeholt).
    "CREATE VIRTUAL TABLE messages_fts USING fts5(
         subject, sender, recipients, body,
         tokenize = 'unicode61 remove_diacritics 2'
     );
     ALTER TABLE messages ADD COLUMN indexed INTEGER NOT NULL DEFAULT 0 CHECK (indexed IN (0, 1));
     CREATE INDEX messages_unindexed ON messages(indexed) WHERE indexed = 0;
     CREATE TRIGGER messages_fts_delete AFTER DELETE ON messages BEGIN
         DELETE FROM messages_fts WHERE rowid = old.id;
     END;",
    // 9: Kalender und Kontakte (CalDAV/CardDAV), eigene DAV-Konten.
    // `raw` ist die Serverfassung; `conflict_raw` die eigene, vom Server
    // abgelehnte Fassung (beide sichtbar, bis der Nutzer entscheidet).
    "CREATE TABLE dav_accounts (
         id        TEXT PRIMARY KEY,
         name      TEXT NOT NULL,
         url       TEXT NOT NULL,
         username  TEXT NOT NULL,
         last_sync INTEGER,
         created   INTEGER NOT NULL DEFAULT (unixepoch())
     );
     CREATE TABLE dav_collections (
         id         INTEGER PRIMARY KEY,
         account_id TEXT NOT NULL REFERENCES dav_accounts(id) ON DELETE CASCADE,
         kind       TEXT NOT NULL CHECK (kind IN ('calendar', 'addressbook')),
         href       TEXT NOT NULL,
         name       TEXT NOT NULL,
         color      TEXT,
         ctag       TEXT,
         enabled    INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
         UNIQUE (account_id, href)
     );
     CREATE TABLE dav_items (
         id            INTEGER PRIMARY KEY,
         collection_id INTEGER NOT NULL REFERENCES dav_collections(id) ON DELETE CASCADE,
         href          TEXT NOT NULL,
         etag          TEXT,
         raw           TEXT NOT NULL,
         title         TEXT NOT NULL DEFAULT '',
         subtitle      TEXT NOT NULL DEFAULT '',
         start_at      INTEGER,
         end_at        INTEGER,
         recurring     INTEGER NOT NULL DEFAULT 0 CHECK (recurring IN (0, 1)),
         conflict_raw  TEXT,
         UNIQUE (collection_id, href)
     );
     CREATE INDEX dav_items_time ON dav_items(collection_id, start_at);",
    // 10: Abgleich-Takt je DAV-Konto und Warteschlange für lokale Änderungen.
    // `raw` ist die lokal gültige Fassung; bei offenen Änderungen (`pending`)
    // hält `base_raw` die Serverfassung, auf der sie beruhen (für das
    // Zusammenführen je Feld). `server_gone`: auf dem Server gelöscht,
    // während lokal geändert wurde (Konflikt).
    "ALTER TABLE dav_accounts ADD COLUMN sync_minutes INTEGER NOT NULL DEFAULT 10
         CHECK (sync_minutes IN (1, 5, 10, 30, 60));
     ALTER TABLE dav_items ADD COLUMN pending TEXT
         CHECK (pending IN ('create', 'update', 'delete'));
     ALTER TABLE dav_items ADD COLUMN base_raw TEXT;
     ALTER TABLE dav_items ADD COLUMN pending_error TEXT;
     ALTER TABLE dav_items ADD COLUMN server_gone INTEGER NOT NULL DEFAULT 0
         CHECK (server_gone IN (0, 1));
     CREATE INDEX dav_items_pending ON dav_items(collection_id) WHERE pending IS NOT NULL;",
    // 11: Gelesen-Markierung vormerken (lokal gesetzt, noch nicht auf dem
    // Server) sowie Abgleich-Takt und letzter Abgleich je Mailkonto.
    "ALTER TABLE messages ADD COLUMN seen_pending INTEGER NOT NULL DEFAULT 0
         CHECK (seen_pending IN (0, 1));
     CREATE INDEX messages_seen_pending ON messages(folder_id) WHERE seen_pending = 1;
     ALTER TABLE accounts ADD COLUMN sync_minutes INTEGER NOT NULL DEFAULT 1
         CHECK (sync_minutes IN (1, 5, 10, 30, 60));
     ALTER TABLE accounts ADD COLUMN last_sync INTEGER;",
    // 12: Kalender und Adressbuch nur auf diesem Gerät (ohne Server). Sie
    // hängen an einem eigenen Konto mit `local = 1`, das nie abgeglichen
    // wird. `active = 0`: in den Einstellungen abgeschaltet (Daten bleiben).
    "ALTER TABLE dav_accounts ADD COLUMN local INTEGER NOT NULL DEFAULT 0
         CHECK (local IN (0, 1));
     ALTER TABLE dav_accounts ADD COLUMN active INTEGER NOT NULL DEFAULT 1
         CHECK (active IN (0, 1));
     CREATE UNIQUE INDEX dav_accounts_one_local ON dav_accounts(local) WHERE local = 1;",
    // 13: HTML-Entwürfe (bereinigtes HTML aus dem Editor; NULL = reiner Text).
    "ALTER TABLE drafts ADD COLUMN html TEXT;",
    // 14: Entschlüsselte Kopien für die Suche (nur bei bewusster Wahl,
    // Entscheidung des Inhabers). Die Kopie hängt an der Nachricht und wird
    // mit ihr gelöscht. `decrypt_state`: 0 offen, 1 Kopie liegt vor,
    // 2 nicht entschlüsselbar. Weiterleitungen: Bezug im Entwurf.
    "CREATE TABLE decrypted_copies (
         message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
         subject    TEXT NOT NULL,
         body       TEXT NOT NULL,
         created    INTEGER NOT NULL DEFAULT (unixepoch())
     );
     ALTER TABLE messages ADD COLUMN decrypt_state INTEGER NOT NULL DEFAULT 0
         CHECK (decrypt_state IN (0, 1, 2));
     CREATE INDEX messages_decrypt_open ON messages(id) WHERE encrypted = 1 AND decrypt_state = 0;
     ALTER TABLE drafts ADD COLUMN forward_of INTEGER;",
    // 15: Anhänge beim Schreiben (im Tresor, bis zum Senden oder Verwerfen;
    // an einen Entwurf gebunden, sobald er gespeichert ist), CONDSTORE je
    // Ordner und sync-token je DAV-Sammlung (schnellerer Abgleich).
    "CREATE TABLE compose_attachments (
         id         INTEGER PRIMARY KEY,
         account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         draft_id   INTEGER REFERENCES drafts(id) ON DELETE CASCADE,
         name       TEXT NOT NULL,
         mime       TEXT NOT NULL,
         data       BLOB NOT NULL,
         created    INTEGER NOT NULL DEFAULT (unixepoch())
     );
     CREATE INDEX compose_attachments_draft ON compose_attachments(draft_id);
     ALTER TABLE folders ADD COLUMN highest_modseq INTEGER;
     ALTER TABLE dav_collections ADD COLUMN sync_token TEXT;",
    // 16: Signatur je Mailkonto (reiner Text).
    "ALTER TABLE accounts ADD COLUMN signature TEXT NOT NULL DEFAULT '';",
    // 17: Abo-Kalender (iCal-Adresse, nur lesbar). `url` hält die
    // https-Adresse des Kalenders; Termine werden bei jeder Aktualisierung
    // vollständig ersetzt. Eigener Takt `refresh_minutes` (andere Werte als
    // beim DAV-Abgleich).
    "ALTER TABLE dav_accounts ADD COLUMN subscription INTEGER NOT NULL DEFAULT 0
         CHECK (subscription IN (0, 1));
     ALTER TABLE dav_accounts ADD COLUMN refresh_minutes INTEGER NOT NULL DEFAULT 60
         CHECK (refresh_minutes IN (15, 30, 60, 180, 360, 1440));",
    // 18: Betreff verschlüsselter Nachrichten außen verbergen (je Konto,
    // Standard aus: außen steht der volle Betreff).
    "ALTER TABLE accounts ADD COLUMN protect_subject INTEGER NOT NULL DEFAULT 0
         CHECK (protect_subject IN (0, 1));",
    // 19: Farbe je Kalender/Adressbuch, nur auf diesem Gerät. Eigene
    // Tabelle, damit der Abgleich (Neuschreiben der Sammlungen) sie nie
    // überschreibt; mit der Sammlung wird auch ihre Farbe gelöscht. Nur
    // Schlüssel der festen Palette (CSS-Variablen der Oberfläche).
    "CREATE TABLE dav_collection_colors (
         collection_id INTEGER PRIMARY KEY REFERENCES dav_collections(id) ON DELETE CASCADE,
         color TEXT NOT NULL CHECK (color IN ('red', 'orange', 'yellow', 'green', 'blue',
                                              'purple', 'brown', 'graphite'))
     );",
    // 20: Umfang des Mail-Abgleichs je Konto (Feature 35): neue Nachrichten
    // nur ab diesem Zeitpunkt (Unix-Sekunden, UTC); NULL = alle.
    "ALTER TABLE accounts ADD COLUMN sync_since INTEGER
         CHECK (sync_since IS NULL OR sync_since >= 0);",
    // 21: Konversationsansicht (Feature 33): Message-IDs aus References und
    // In-Reply-To, durch Leerzeichen getrennt (älteste zuerst); NULL = noch
    // nicht berechnet, leer = keine. Wird nachträglich aus den Kopfzeilen
    // berechnet.
    "ALTER TABLE messages ADD COLUMN thread_refs TEXT
         CHECK (thread_refs IS NULL OR length(thread_refs) <= 50000);",
    // 22: Leistung bei vielen Nachrichten (#145). Zähler gesamt/ungelesen
    // nur aus dem Index; Nachberechnung von Vorschau und Konversations-
    // bezügen findet offene Zeilen ohne Durchlauf; Konversationsliste aus
    // dem Index (ohne die großen Zeilen mit dem Inhalt zu lesen).
    "CREATE INDEX messages_folder_flags ON messages(folder_id, account_id, flags);
     CREATE INDEX messages_preview_open ON messages(folder_id, account_id)
         WHERE preview IS NULL;
     CREATE INDEX messages_threads_open ON messages(folder_id, account_id)
         WHERE thread_refs IS NULL;
     CREATE INDEX messages_folder_threads
         ON messages(folder_id, account_id, date DESC, uid DESC, message_id, thread_refs);
     ANALYZE;",
    // 23: Löschen im Hintergrund (#147): lokal sofort entfernt, der
    // Serverauftrag wartet hier bis zum nächsten Abgleich. `to_trash`:
    // in den Papierkorb verschieben, sonst endgültig (bestätigt).
    "CREATE TABLE pending_removals (
         account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         folder_id   INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
         uidvalidity INTEGER NOT NULL,
         uid         INTEGER NOT NULL,
         to_trash    INTEGER NOT NULL CHECK (to_trash IN (0, 1)),
         PRIMARY KEY (folder_id, uid)
     );",
    // 24: Absender-Aliase je Konto (#152). `managed`: vom Relay geliefert
    // (smc-config.v3), schreibgeschützt.
    "CREATE TABLE account_aliases (
         id         INTEGER PRIMARY KEY,
         account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         email      TEXT NOT NULL COLLATE NOCASE CHECK (length(email) <= 254),
         name       TEXT CHECK (name IS NULL OR length(name) <= 100),
         managed    INTEGER NOT NULL DEFAULT 0 CHECK (managed IN (0, 1)),
         UNIQUE (account_id, email)
     );
     -- Beantwortet/Weitergeleitet (#152): lokal gesetzte Markierungen, die
     -- noch an den Server gehen (wie seen_pending), und der Bezug eines
     -- Sendeauftrags auf die Originalnachricht (gesetzt erst nach Annahme
     -- durch den SMTP-Server).
     ALTER TABLE messages ADD COLUMN flags_pending TEXT
         CHECK (flags_pending IS NULL OR length(flags_pending) <= 100);
     CREATE INDEX messages_flags_pending ON messages(folder_id)
         WHERE flags_pending IS NOT NULL;
     ALTER TABLE outbox ADD COLUMN mark_message INTEGER;
     ALTER TABLE outbox ADD COLUMN mark_flag TEXT
         CHECK (mark_flag IS NULL OR mark_flag IN ('\\Answered', '$Forwarded'));",
    // 25: Reaktionen (#165, RFC 9078). `message`: die empfangene
    // Reaktionsnachricht (mit ihr gelöscht); NULL bei eigenen, nach der
    // SMTP-Annahme vermerkten. `target`: Message-ID der Originalnachricht.
    // Der Postausgang merkt sich Ziel und Emoji eines Reaktionsauftrags.
    "CREATE TABLE reactions (
         id         INTEGER PRIMARY KEY,
         account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         target     TEXT NOT NULL CHECK (length(target) <= 998),
         sender     TEXT NOT NULL COLLATE NOCASE CHECK (length(sender) <= 254),
         emoji      TEXT NOT NULL CHECK (length(emoji) BETWEEN 1 AND 64),
         date       INTEGER,
         message    INTEGER UNIQUE REFERENCES messages(id) ON DELETE CASCADE
     );
     CREATE INDEX reactions_target ON reactions(account_id, target);
     ALTER TABLE outbox ADD COLUMN reaction TEXT
         CHECK (reaction IS NULL OR length(reaction) BETWEEN 1 AND 64);
     ALTER TABLE outbox ADD COLUMN reaction_target TEXT
         CHECK (reaction_target IS NULL OR length(reaction_target) <= 998);",
    // 26: Arbeitskopien von Entwürfen aus dem IMAP-Entwurfsordner (#193):
    // Verweis auf die Server-Nachricht. `changed`: Inhalt geändert;
    // `rev`: Zahl der Änderungen; `uploads`: je Zeile „rev Message-ID“.
    "CREATE TABLE draft_origins (
         draft_id    INTEGER PRIMARY KEY REFERENCES drafts(id) ON DELETE CASCADE,
         account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
         folder_id   INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
         uidvalidity INTEGER NOT NULL,
         uid         INTEGER NOT NULL,
         changed     INTEGER NOT NULL DEFAULT 0 CHECK (changed IN (0, 1)),
         rev         INTEGER NOT NULL DEFAULT 0,
         uploads     TEXT NOT NULL DEFAULT ''
     );",
];

fn migrate(conn: &Connection) -> Result<()> {
    debug_assert_eq!(MIGRATIONS.len() as i64, SCHEMA_VERSION);
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
        conn.execute_batch(&format!(
            "BEGIN; {sql} PRAGMA user_version = {}; COMMIT;",
            i + 1
        ))?;
    }
    Ok(())
}
