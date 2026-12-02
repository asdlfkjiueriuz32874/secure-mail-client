//! Befehle für Konten.
//!
//! Vertrauensgrenze: Eingaben aus der Oberfläche werden im Mail-Kern geprüft.
//! Passwörter gehen nur in den Schlüsselbund (oder bleiben bis zur Sperre im
//! Arbeitsspeicher) und nie an die Oberfläche zurück.
//! Sicherer Fehlerzustand: Ein Konto wird erst gespeichert, wenn IMAP- und
//! SMTP-Anmeldung mit strikter TLS-Prüfung gelungen sind. Wird währenddessen
//! gesperrt, bricht der Vorgang ab und nichts wird gespeichert.

use std::sync::Arc;

use mailkern::account::{self, Account, NewAccount, Security, Server};
use mailkern::credentials::{CredentialKey, Service};
use mailkern::{imap, smtp};
use serde::{Deserialize, Serialize};
use tauri::State;
use zeroize::Zeroizing;

use crate::{AppState, CmdResult};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    id: String,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddResult {
    account: AccountView,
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

/// Führt einen Netzwerkauftrag aus und bricht ihn bei einer Sperre ab.
async fn cancellable<T>(
    state: &AppState,
    fut: impl Future<Output = mailkern::Result<T>>,
) -> CmdResult<T> {
    let mut rx = state.lock_gen.subscribe();
    tokio::select! {
        r = fut => r.map_err(kern),
        _ = rx.changed() => Err(kern(mailkern::Error::Cancelled)),
    }
}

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
) -> CmdResult<AddResult> {
    let password = Zeroizing::new(password);
    if password.is_empty() || password.len() > MAX_PASSWORD {
        return Err("Passwort fehlt oder ist zu lang.".into());
    }
    let new = NewAccount {
        name: input.name,
        email: input.email,
        username: input.username,
        imap: Server {
            host: input.imap_host,
            port: input.imap_port,
            security: Security::parse(&input.imap_security).map_err(kern)?,
        },
        smtp: Server {
            host: input.smtp_host,
            port: input.smtp_port,
            security: Security::parse(&input.smtp_security).map_err(kern)?,
        },
    }
    .validate()
    .map_err(kern)?;

    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let session = vault
        .current_session()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;

    // Erst prüfen, dann speichern.
    cancellable(&state, async {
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
            Ok(account::create(c, new).map_err(kern))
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

#[tauri::command]
pub fn delete_account(state: State<'_, Arc<AppState>>, id: String) -> CmdResult<()> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor_err(tresor::Error::Locked))?;
    let acc = vault
        .with_conn(|c, _| Ok(account::get(c, &id)))
        .map_err(tresor_err)?
        .map_err(kern)?;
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
    cancellable(&state, async {
        let mut s = imap::connect(&acc.imap, &acc.username, &imap_pw, &state.trust).await?;
        let _ = s.logout().await;
        smtp::test_login(&acc.smtp, &acc.username, &smtp_pw, &state.trust).await
    })
    .await
}
