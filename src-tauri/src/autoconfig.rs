//! Konfiguration vom Relay laden und anwenden (Download → Anwenden →
//! Neustart).
//!
//! - Abruf nur mit Relay-Token (Schlüsselbund oder laufende Sitzung) über
//!   dieselbe geprüfte Verbindung wie der Tunnel. Der Inhalt bleibt bis zum
//!   Anwenden nur im Arbeitsspeicher; die Oberfläche sieht nie Passwörter.
//! - Anwenden prüft jede Anmeldung wie die manuelle Einrichtung und legt
//!   Passwörter nur im Schlüsselbund ab. Vom Relay eingerichtete Einträge
//!   sind schreibgeschützt (`mailkern::autoconfig`).

use std::sync::{Arc, Mutex};

use mailkern::autoconfig::{self, ClientConfig, Managed, Preview};
use mailkern::credentials::CredentialKey;
use mailkern::dav::client::DavClient;
use mailkern::dav::store as dstore;
use mailkern::relay::{self, Mode, RelayConfig};
use mailkern::store::{Db, VaultDb};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::{AppState, CmdResult};

/// Geladene, noch nicht angewendete Konfiguration.
#[derive(Default)]
pub struct Pending(Mutex<Option<ClientConfig>>);

impl Pending {
    /// Bei Sperre verwerfen.
    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

fn db(state: &AppState) -> CmdResult<VaultDb> {
    state
        .vault()
        .and_then(VaultDb::new)
        .ok_or_else(|| tresor::Error::Locked.to_string())
}

/// Relay-Einstellung mit Token; ohne Token kein Abruf.
pub(crate) fn relay_config(app: &AppHandle, state: &AppState) -> CmdResult<RelayConfig> {
    let dir = crate::relay::config_dir(app)?;
    let f = crate::relay::load(&dir)
        .map_err(|_| "Relay-Einstellung ist ungültig.".to_owned())?
        .filter(|f| !f.url.trim().is_empty())
        .ok_or_else(|| "Bitte zuerst die Relay-Adresse eintragen.".to_owned())?;
    let url = relay::parse_url(&f.url).map_err(kern)?;
    let token = crate::relay::keyring_token(&url)
        .or_else(|| match relay::mode() {
            Mode::Relay(c) if c.url() == &url => {
                Some(zeroize::Zeroizing::new(c.token().to_owned()))
            }
            _ => None,
        })
        .ok_or_else(|| "Bitte zuerst das Relay-Token eintragen und speichern.".to_owned())?;
    RelayConfig::new(url.as_str(), &token, f.pin.as_deref(), state.trust.clone()).map_err(kern)
}

/// Schritt 1: Konfiguration laden und prüfen; Vorschau ohne Passwörter.
#[tauri::command]
pub async fn relay_config_fetch(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> CmdResult<Preview> {
    let db = db(&state)?;
    let cfg = relay_config(&app, &state)?;
    let data = crate::cancellable(&state, relay::fetch_config(&cfg)).await?;
    let parsed = match autoconfig::parse_fetched(&data, cfg.token()).map_err(kern)? {
        autoconfig::Fetched::Config(c) => c,
        // Remote-Wipe (Feature 40): Anweisung über denselben geprüften Kanal.
        autoconfig::Fetched::SealedWipe(order) => {
            // #184: Meldung nach dem tatsächlichen Ergebnis.
            return Err(match crate::wipe::execute(&app, state.inner(), order).await {
                crate::wipe::Outcome::Done { complete: true } => {
                    "Der Betreiber des Relay hat ein Remote-Wipe angewiesen; die Konten wurden entfernt."
                }
                crate::wipe::Outcome::Done { complete: false } => {
                    "Der Betreiber des Relay hat ein Remote-Wipe angewiesen; es konnte nicht alles entfernt werden."
                }
                crate::wipe::Outcome::Refused => {
                    "Der Betreiber des Relay hat ein Remote-Wipe angewiesen, das über die eingestellte Grenze hinausgeht; es wurde nichts gelöscht."
                }
                crate::wipe::Outcome::Nothing => {
                    "Für dieses Token liegt eine Lösch-Anweisung vor; es wurde nichts übernommen."
                }
            }
            .into());
        }
        // Klartext-Anweisungen liefert `parse_fetched` nicht mehr (#184).
        autoconfig::Fetched::Wipe(_) => {
            return Err("Unverschlüsselte Lösch-Anweisung abgelehnt.".into());
        }
    };
    let preview = db
        .run(|c| Ok(autoconfig::preview(&parsed, &autoconfig::managed(c)?)))
        .map_err(kern)?;
    *state.autoconfig.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(parsed);
    Ok(preview)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyEntry {
    kind: &'static str,
    id: String,
    name: String,
    ok: bool,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    entries: Vec<ApplyEntry>,
    /// Nicht mehr in der Konfiguration: wieder normal bearbeitbar.
    released: usize,
}

/// Schritt 2: anwenden. Jede Anmeldung wird vor dem Speichern geprüft;
/// Fehler einzelner Einträge stoppen die übrigen nicht.
#[tauri::command]
pub async fn relay_config_apply(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> CmdResult<ApplyReport> {
    let db = db(&state)?;
    let cfg = state
        .autoconfig
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| "Bitte zuerst die Konfiguration vom Relay laden.".to_owned())?;
    let mut m = db.run(|c| autoconfig::managed(c)).map_err(kern)?;
    let mut entries = Vec::new();

    for a in cfg.accounts {
        let local = m
            .accounts
            .get(&a.id)
            .filter(|id| db.run(|c| mailkern::account::get(c, id)).is_ok())
            .cloned();
        let name = a.account.name.clone();
        let aliases = a.aliases;
        let r = match local {
            Some(id) => crate::accounts::update_account_impl(
                &state,
                id.clone(),
                a.account,
                Some(a.password),
            )
            .await
            .map(|_| id),
            None => crate::accounts::add_account_impl(&state, a.account, a.password, None)
                .await
                .map(|r| r.account.id),
        };
        // #152: Aliase des Relays ersetzen die bisher gelieferten.
        let r = match r {
            Ok(id) => db
                .run(|c| mailkern::aliases::replace_managed(c, &id, &aliases))
                .map(|_| id)
                .map_err(kern),
            Err(e) => Err(e),
        };
        if let Ok(id) = &r {
            m.accounts.insert(a.id.clone(), id.clone());
        }
        entries.push(ApplyEntry {
            kind: "account",
            id: a.id,
            name,
            ok: r.is_ok(),
            error: r.err(),
        });
    }

    for d in cfg.dav {
        let local = m
            .dav
            .get(&d.id)
            .and_then(|id| db.run(|c| dstore::get_account(c, id)).ok());
        let name = d.name.clone();
        let r: CmdResult<String> = match local {
            // Gleiche Adresse und gleicher Benutzer: Anmeldung prüfen,
            // dann nur das Passwort erneuern.
            Some(acc) if acc.url == d.url.as_str() && acc.username == d.username => {
                let probe =
                    DavClient::new(&state.trust, d.url.clone(), &d.username, d.password.clone())
                        .map_err(kern)?;
                match crate::cancellable(&state, probe.discover()).await {
                    Ok(_) => state
                        .creds
                        .store(
                            &CredentialKey::dav(&acc.id, &d.url, &d.username),
                            &d.password,
                        )
                        .map(|_| acc.id.clone())
                        .map_err(kern),
                    Err(e) => Err(e),
                }
            }
            // Geändert: neu anlegen, dann das alte Konto entfernen.
            Some(acc) => {
                let r = crate::dav::dav_add_account_impl(
                    &app,
                    &state,
                    d.name.clone(),
                    d.url.to_string(),
                    d.username.clone(),
                    d.password,
                )
                .await
                .map(|r| r.account.id);
                if r.is_ok() {
                    let _ = crate::dav::dav_delete_account_impl(&state, &acc.id);
                }
                r
            }
            None => crate::dav::dav_add_account_impl(
                &app,
                &state,
                d.name.clone(),
                d.url.to_string(),
                d.username.clone(),
                d.password,
            )
            .await
            .map(|r| r.account.id),
        };
        if let Ok(id) = &r {
            m.dav.insert(d.id.clone(), id.clone());
        }
        entries.push(ApplyEntry {
            kind: "dav",
            id: d.id,
            name,
            ok: r.is_ok(),
            error: r.err(),
        });
    }

    // Einträge, die der Relay nicht mehr liefert, werden freigegeben (nichts
    // wird gelöscht).
    let keep_acc: Vec<&String> = entries
        .iter()
        .filter(|e| e.kind == "account")
        .map(|e| &e.id)
        .collect();
    let keep_dav: Vec<&String> = entries
        .iter()
        .filter(|e| e.kind == "dav")
        .map(|e| &e.id)
        .collect();
    let before = m.accounts.len() + m.dav.len();
    for (k, local) in &m.accounts {
        if !keep_acc.contains(&k) {
            let _ = db.run(|c| mailkern::aliases::release_managed(c, local));
        }
    }
    m.accounts.retain(|k, _| keep_acc.contains(&k));
    m.dav.retain(|k, _| keep_dav.contains(&k));
    let released = before - m.accounts.len() - m.dav.len();
    db.run(|c| autoconfig::save_managed(c, &m)).map_err(kern)?;
    // #142: Mit angewendeter Konfiguration ist der Relay festgelegt
    // (eingeschaltet, nicht mehr abschaltbar). Gilt ab dem Neustart.
    if entries.iter().any(|e| e.ok) {
        crate::relay::lock(&app)?;
    }
    Ok(ApplyReport { entries, released })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedIds {
    accounts: Vec<String>,
    dav: Vec<String>,
}

/// Vom Relay eingerichtete Konten und DAV-Konten (für die Kennzeichnung).
#[tauri::command]
pub fn relay_managed(state: State<'_, Arc<AppState>>) -> CmdResult<ManagedIds> {
    let m: Managed = db(&state)?.run(|c| autoconfig::managed(c)).map_err(kern)?;
    Ok(ManagedIds {
        accounts: m.accounts.into_values().collect(),
        dav: m.dav.into_values().collect(),
    })
}

/// Schritt 3: App neu starten.
#[tauri::command]
pub fn app_restart(app: AppHandle) {
    app.restart();
}
