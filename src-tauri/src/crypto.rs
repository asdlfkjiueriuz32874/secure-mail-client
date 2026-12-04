//! Einstellungen zur Verschlüsselung und entschlüsselte Kopien für die Suche.
//!
//! - „Automatisch verschlüsseln, wenn Schlüssel vorhanden“ (Standard an):
//!   Vorgabe für das Schreibfenster. Welche Schlüssel genutzt werden und ob
//!   alle Empfänger einen haben, entscheidet weiterhin der Kern beim Senden.
//! - „Verschlüsselte Nachrichten durchsuchbar machen“ (Standard aus,
//!   Entscheidung des Inhabers): entschlüsselte Kopien von Betreff und Text
//!   im Tresor und im Volltextindex. Abschalten löscht Kopien und Index.
//!   Entschlüsselt wird nur im entsperrten Zustand, im Hintergrund nach
//!   jedem Abgleich und vor einer Suche; nie werden Klartexte protokolliert.

use std::collections::HashMap;
use std::sync::Arc;

use mailkern::decrypted;
use mailkern::send;
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::State;

use crate::{AppState, CmdResult};

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoPrefs {
    auto_encrypt: bool,
    search_encrypted: bool,
    /// Verschlüsselte Nachrichten, deren Kopie noch aussteht.
    pending_copies: i64,
}

fn prefs(db: &VaultDb) -> CmdResult<CryptoPrefs> {
    db.run(|c| {
        Ok(CryptoPrefs {
            auto_encrypt: send::auto_encrypt(c)?,
            search_encrypted: decrypted::enabled(c)?,
            pending_copies: decrypted::pending(c)?,
        })
    })
    .map_err(kern)
}

#[tauri::command]
pub fn crypto_preferences_get(state: State<'_, Arc<AppState>>) -> CmdResult<CryptoPrefs> {
    prefs(&db(&state)?)
}

/// Speichert beide Schalter. Abschalten der Suche löscht sofort alle
/// entschlüsselten Kopien und ihre Indexeinträge.
#[tauri::command]
pub async fn crypto_preferences_set(
    state: State<'_, Arc<AppState>>,
    auto_encrypt: bool,
    search_encrypted: bool,
) -> CmdResult<CryptoPrefs> {
    let db = db(&state)?;
    db.run(|c| send::set_auto_encrypt(c, auto_encrypt))
        .map_err(kern)?;
    let was = db.run(|c| decrypted::enabled(c)).map_err(kern)?;
    if was != search_encrypted {
        db.run(|c| decrypted::set_enabled(c, search_encrypted))
            .map_err(kern)?;
    }
    if search_encrypted {
        index_encrypted(&state).await;
    }
    prefs(&db)
}

/// Legt ausstehende entschlüsselte Kopien an (nur wenn eingeschaltet und
/// entsperrt). Läuft in Teilen, damit eine Sperre schnell greift.
pub(crate) async fn index_encrypted(state: &AppState) {
    let Ok(db) = db(state) else { return };
    let _ = tauri::async_runtime::spawn_blocking(move || {
        let mut cache = HashMap::new();
        for _ in 0..200 {
            let n = db.run(|c| {
                decrypted::process(c, decrypted::BATCH, decrypted::open_with_keys(&mut cache))
            });
            match n {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
}
