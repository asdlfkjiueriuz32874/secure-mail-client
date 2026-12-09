//! Befehle für Konten.
//!
//! Vertrauensgrenze: Eingaben aus der Oberfläche werden im Mail-Kern geprüft.
//! Passwörter gehen nur in den Schlüsselbund (oder bleiben bis zur Sperre im
//! Arbeitsspeicher) und nie an die Oberfläche zurück.
//! Sicherer Fehlerzustand: Ein Konto wird erst gespeichert, wenn IMAP- und
//! SMTP-Anmeldung mit strikter TLS-Prüfung gelungen sind. Wird währenddessen
//! gesperrt, bricht der Vorgang ab und nichts wird gespeichert.

use std::sync::Arc;

use mailkern::account::{self, Account, DeletionSummary, NewAccount, Security, Server};
use mailkern::credentials::{self, CredentialKey, Service};
use mailkern::{imap, smtp};
use serde::{Deserialize, Serialize};
use tauri::State;
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub(crate) id: String,
    name: String,
    email: String,
    username: String,
    imap_host: String,
    imap_port: u16,
    imap_security: &'static str,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: &'static str,
}

impl From<Account> for AccountView {
    fn from(a: Account) -> Self {
        AccountView {
            id: a.id,
            name: a.name,
            email: a.email,
            username: a.username,
            imap_host: a.imap.host,
            imap_port: a.imap.port,
            imap_security: a.imap.security.as_str(),
            smtp_host: a.smtp.host,
            smtp_port: a.smtp.port,
            smtp_security: a.smtp.security.as_str(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountInput {
    name: String,
    email: String,
    username: String,
    imap_host: String,
    imap_port: u16,
    imap_security: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String,
}

impl AccountInput {
    fn into_new(self) -> CmdResult<NewAccount> {
        Ok(NewAccount {
            name: self.name,
            email: self.email,
            username: self.username,
            imap: Server {
                host: self.imap_host,
                port: self.imap_port,
                security: Security::parse(&self.imap_security).map_err(kern)?,
            },
            smtp: Server {
                host: self.smtp_host,
                port: self.smtp_port,
                security: Security::parse(&self.smtp_security).map_err(kern)?,
            },
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddResult {
    pub(crate) account: AccountView,
    /// `false`: kein Schlüsselbund, Passwort gilt nur bis zur Sperre.
    credentials_persistent: bool,
}

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn tresor_err(e: tresor::Error) -> String {
    e.to_string()
}

const MAX_PASSWORD: usize = 1024;

#[tauri::command]
pub fn list_accounts(state: State<'_, Arc<AppState>>) -> CmdResult<Vec<AccountView>> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    vault
        .with_conn(|c, _| Ok(account::list(c).map_err(|e| e.to_string())))
        .map_err(tresor_err)?
        .map(|v| v.into_iter().map(AccountView::from).collect())
}

#[tauri::command]
pub async fn add_account(
    state: State<'_, Arc<AppState>>,
    input: AccountInput,
    password: String,
    since_months: Option<u32>,
) -> CmdResult<AddResult> {
    let password = Zeroizing::new(password);
    let new = input.into_new()?.validate().map_err(kern)?;
    // Umfang des Abgleichs (Feature 35) vor dem ersten Abgleich festlegen.
    let since = since_months
        .map(|m| account::since_months(now(), m))
        .transpose()
        .map_err(kern)?;
    add_account_impl(&state, new, password, since).await
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Konto anlegen (auch für die Konfiguration vom Relay): erst Anmeldung
/// prüfen, dann speichern, Passwort in den Schlüsselbund.
pub(crate) async fn add_account_impl(
    state: &AppState,
    new: NewAccount,
    password: Zeroizing<String>,
    since: Option<i64>,
) -> CmdResult<AddResult> {
    if password.is_empty() || password.len() > MAX_PASSWORD {
        return Err("Passwort fehlt oder ist zu lang.".into());
    }

    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let session = vault
        .current_session()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;

    // Erst prüfen, dann speichern.
    crate::cancellable(state, async {
        let mut s = imap::connect(&new.imap, &new.username, &password, &state.trust).await?;
        let _ = s.logout().await;
        smtp::test_login(&new.smtp, &new.username, &password, &state.trust).await
    })
    .await?;

    // Ergebnis nur in derselben Sitzung übernehmen.
    let created = vault
        .with_conn(|c, guard| {
            if guard.session() != session {
                return Err(tresor::Error::Locked);
            }
            Ok(account::create(c, new).and_then(|a| {
                account::set_sync_since(c, &a.id, since)?;
                Ok(a)
            }))
            .map(|r| r.map_err(kern))
        })
        .map_err(tresor_err)??;

    let store = |svc| {
        state
            .creds
            .store(&CredentialKey::new(&created, svc), &password)
    };
    if let Err(e) = store(Service::Imap).and_then(|_| store(Service::Smtp)) {
        // Ohne gespeichertes Passwort kein halbes Konto zurücklassen.
        let _ = vault.with_conn(|c, _| Ok(account::delete(c, &created.id)));
        return Err(kern(e));
    }
    Ok(AddResult {
        credentials_persistent: state.creds.persistent(),
        account: created.into(),
    })
}

const BUSY: &str =
    "Für dieses Konto läuft gerade ein Abgleich oder Versand. Bitte gleich erneut versuchen.";

/// Was beim Löschen mit entfernt wird, für die Bestätigung in der Oberfläche.
#[tauri::command]
pub fn account_deletion_summary(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> CmdResult<DeletionSummary> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    vault
        .with_conn(|c, _| Ok(account::deletion_summary(c, &id)))
        .map_err(tresor_err)?
        .map_err(kern)
}

/// Konto in der Liste nach oben/unten (#150).
#[tauri::command]
pub fn reorder_account(state: State<'_, Arc<AppState>>, id: String, up: bool) -> CmdResult<()> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::account::reorder(c, &id, up))
        .map_err(kern)
}

#[tauri::command]
pub fn delete_account(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::autoconfig::ensure_not_managed_account(c, &id))
        .map_err(kern)?;
    delete_account_impl(&state, &id)
}

/// Konto samt Zugangsdaten im Schlüsselbund löschen (auch beim
/// Remote-Wipe, dort ohne Schreibschutz der verwalteten Konten).
pub(crate) fn delete_account_impl(state: &AppState, id: &str) -> CmdResult<()> {
    let id = id.to_owned();
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let acc = vault
        .with_conn(|c, _| Ok(account::get(c, &id)))
        .map_err(tresor_err)?
        .map_err(kern)?;
    // Nicht während eines Abgleichs oder Löschauftrags desselben Kontos.
    if !state.running.start(&acc.id) {
        return Err(BUSY.into());
    }
    let r = (|| {
        for svc in [Service::Imap, Service::Smtp] {
            state
                .creds
                .remove(&CredentialKey::new(&acc, svc))
                .map_err(kern)?;
        }
        vault
            .with_conn(|c, _| Ok(account::delete(c, &acc.id)))
            .map_err(tresor_err)?
            .map_err(kern)
    })();
    state.running.stop(&acc.id);
    r
}

/// Ändert ein Konto.
///
/// - Geänderte Server, Ports, Benutzernamen, Verschlüsselungsart oder ein neues
///   Passwort: Vor dem Speichern muss die Anmeldung mit strikter TLS-Prüfung
///   gelingen.
/// - Ein gespeichertes Passwort wird nie für ein anderes Ziel (Server, Port,
///   Benutzername) verwendet; dafür ist ein Passwort anzugeben.
/// - Neues IMAP-Ziel: Die lokalen Nachrichten gehören zu einem anderen
///   Postfach und werden verworfen.
#[tauri::command]
pub async fn update_account(
    state: State<'_, Arc<AppState>>,
    id: String,
    input: AccountInput,
    password: Option<String>,
) -> CmdResult<AccountView> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::autoconfig::ensure_not_managed_account(c, &id))
        .map_err(kern)?;
    let password = password.filter(|p| !p.is_empty()).map(Zeroizing::new);
    let new = input.into_new()?.validate().map_err(kern)?;
    update_account_impl(&state, id, new, password).await
}

/// Konto ändern (auch für die Konfiguration vom Relay, dort ohne
/// Schreibschutzprüfung).
pub(crate) async fn update_account_impl(
    state: &AppState,
    id: String,
    new: NewAccount,
    password: Option<Zeroizing<String>>,
) -> CmdResult<AccountView> {
    if password.as_ref().is_some_and(|p| p.len() > MAX_PASSWORD) {
        return Err("Passwort ist zu lang.".into());
    }
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let session = vault
        .current_session()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let old = vault
        .with_conn(|c, _| Ok(account::get(c, &id)))
        .map_err(tresor_err)?
        .map_err(kern)?;
    let ch = account::changes(&old, &new);
    if (ch.imap_target || ch.smtp_target) && password.is_none() {
        return Err(
            "Für geänderte Server, Ports oder Benutzernamen ist das Passwort erneut einzugeben."
                .into(),
        );
    }
    if !state.running.start(&old.id) {
        return Err(BUSY.into());
    }
    let result = async {
        // Auch ein neues Passwort allein wird vor dem Speichern geprüft.
        if ch.connection || password.is_some() {
            let load = |svc| -> CmdResult<Zeroizing<String>> {
                match &password {
                    Some(p) => Ok(p.clone()),
                    None => state
                        .creds
                        .load(&CredentialKey::new(&old, svc))
                        .map_err(kern)?
                        .ok_or_else(|| kern(mailkern::Error::MissingCredentials)),
                }
            };
            let (imap_pw, smtp_pw) = (load(Service::Imap)?, load(Service::Smtp)?);
            crate::cancellable(state, async {
                let mut s = imap::connect(&new.imap, &new.username, &imap_pw, &state.trust).await?;
                let _ = s.logout().await;
                smtp::test_login(&new.smtp, &new.username, &smtp_pw, &state.trust).await
            })
            .await?;
        }
        // Nur in derselben Tresor-Sitzung übernehmen.
        let (updated, _) = vault
            .with_conn(|c, guard| {
                if guard.session() != session {
                    return Err(tresor::Error::Locked);
                }
                Ok(account::update(c, &old.id, new).map_err(kern))
            })
            .map_err(tresor_err)??;
        credentials::rebind(
            state.creds.as_ref(),
            &old,
            &updated,
            password.as_deref().map(|p| p.as_str()),
        )
        .map_err(kern)?;
        Ok(AccountView::from(updated))
    }
    .await;
    state.running.stop(&old.id);
    result
}

#[tauri::command]
pub async fn test_account(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let acc = vault
        .with_conn(|c, _| Ok(account::get(c, &id)))
        .map_err(tresor_err)?
        .map_err(kern)?;
    let load = |svc| -> CmdResult<Zeroizing<String>> {
        state
            .creds
            .load(&CredentialKey::new(&acc, svc))
            .map_err(kern)?
            .ok_or_else(|| kern(mailkern::Error::MissingCredentials))
    };
    let (imap_pw, smtp_pw) = (load(Service::Imap)?, load(Service::Smtp)?);
    crate::cancellable(&state, async {
        let mut s = imap::connect(&acc.imap, &acc.username, &imap_pw, &state.trust).await?;
        let _ = s.logout().await;
        smtp::test_login(&acc.smtp, &acc.username, &smtp_pw, &state.trust).await
    })
    .await
}

fn db(state: &AppState) -> CmdResult<mailkern::store::VaultDb> {
    state
        .vault()
        .and_then(mailkern::store::VaultDb::new)
        .ok_or_else(|| tresor_err(tresor::Error::Locked))
}

/// Passwort von Hand eingeben, wenn der Schlüsselbund den Zugriff verweigert
/// oder kein Passwort hat. `remember`: im Schlüsselbund speichern, sonst nur
/// bis zur Sperre im Arbeitsspeicher. Gilt für IMAP und SMTP des Kontos.
#[tauri::command]
pub fn account_password(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    password: String,
    remember: bool,
) -> CmdResult<()> {
    let password = Zeroizing::new(password);
    if password.is_empty() || password.len() > 1024 {
        return Err("Passwort fehlt oder ist zu lang.".into());
    }
    let acc =
        mailkern::store::Db::run(&db(&state)?, |c| account::get(c, &account_id)).map_err(kern)?;
    for svc in [Service::Imap, Service::Smtp] {
        let key = CredentialKey::new(&acc, svc);
        if remember {
            state.creds.store(&key, &password).map_err(kern)?;
        } else {
            state
                .creds_cache
                .remember_for_session(&key, &password)
                .map_err(kern)?;
        }
    }
    Ok(())
}

/// Gespeichertes Passwort entfernen (Schlüsselbund und Zwischenspeicher).
/// Danach fragt die App beim nächsten Bedarf erneut.
#[tauri::command]
pub fn forget_account_password(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<()> {
    let acc = mailkern::store::Db::run(&db(&state)?, |c| {
        mailkern::autoconfig::ensure_not_managed_account(c, &account_id)?;
        account::get(c, &account_id)
    })
    .map_err(kern)?;
    for svc in [Service::Imap, Service::Smtp] {
        state
            .creds
            .remove(&CredentialKey::new(&acc, svc))
            .map_err(kern)?;
    }
    Ok(())
}

/// Signatur eines Mailkontos (reiner Text).
#[tauri::command]
pub fn account_signature_get(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<String> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::account::signature(c, &account_id))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn account_signature_set(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    text: String,
) -> CmdResult<()> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::account::set_signature(c, &account_id, &text))
        .map_err(|e| e.to_string())
}

/// Umfang des Mail-Abgleichs (Feature 35): Stichtag (Unix-Sekunden) oder
/// `None` für alle Nachrichten.
#[tauri::command]
pub fn account_sync_since_get(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Option<i64>> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| account::sync_since(c, &account_id))
        .map_err(|e| e.to_string())
}

/// Setzt den Umfang: `months` = letzte n Monate ab heute, `None` = alle.
#[tauri::command]
pub fn account_sync_since_set(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    months: Option<u32>,
) -> CmdResult<Option<i64>> {
    use mailkern::store::Db;
    let since = months
        .map(|m| account::since_months(now(), m))
        .transpose()
        .map_err(|e| e.to_string())?;
    db(&state)?
        .run(|c| account::set_sync_since(c, &account_id, since))
        .map_err(|e| e.to_string())?;
    Ok(since)
}

/// Betreff verschlüsselter Nachrichten außen verbergen (je Konto).
#[tauri::command]
pub fn account_protect_subject_get(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<bool> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::account::protect_subject(c, &account_id))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn account_protect_subject_set(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    on: bool,
) -> CmdResult<()> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::account::set_protect_subject(c, &account_id, on))
        .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ Aliase
// #152 (Feature 41/42). Aliase sind weitere Absenderadressen eines Kontos.
// Bei vom Relay eingerichteten Konten sind sie schreibgeschützt (sie kommen
// aus der Relay-Config).

/// Aliase eines Kontos.
#[tauri::command]
pub fn aliases_list(
    state: State<'_, Arc<AppState>>,
    account_id: String,
) -> CmdResult<Vec<mailkern::aliases::Alias>> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| mailkern::aliases::list(c, &account_id))
        .map_err(kern)
}

/// Alias anlegen (`id` leer) oder ändern.
#[tauri::command]
pub fn alias_save(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    id: Option<i64>,
    email: String,
    name: Option<String>,
) -> CmdResult<mailkern::aliases::Alias> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| {
            mailkern::autoconfig::ensure_not_managed_account(c, &account_id)?;
            mailkern::aliases::save(c, &account_id, id, &email, name.as_deref())
        })
        .map_err(kern)
}

#[tauri::command]
pub fn alias_delete(state: State<'_, Arc<AppState>>, account_id: String, id: i64) -> CmdResult<()> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| {
            mailkern::autoconfig::ensure_not_managed_account(c, &account_id)?;
            mailkern::aliases::delete(c, &account_id, id)
        })
        .map_err(kern)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Senders {
    senders: Vec<mailkern::aliases::Sender>,
    /// Zuletzt genutzter Absender (Vorauswahl für neue Nachrichten).
    last: Option<mailkern::aliases::LastSender>,
}

/// Wählbare Absender aller Konten für das Feld „Von“.
#[tauri::command]
pub fn senders_list(state: State<'_, Arc<AppState>>) -> CmdResult<Senders> {
    use mailkern::store::Db;
    db(&state)?
        .run(|c| {
            Ok(Senders {
                senders: mailkern::aliases::senders(c)?,
                last: mailkern::aliases::last_sender(c)?,
            })
        })
        .map_err(kern)
}
