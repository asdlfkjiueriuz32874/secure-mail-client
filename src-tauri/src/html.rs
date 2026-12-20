//! Abgeschottete HTML-Ansicht (Konzept Abschn. 7 „Anzeige“).
//!
//! - Der Kern bereinigt das HTML ([`mailkern::html_view`]) und liefert es
//!   über ein eigenes Protokoll `smc-html` aus, also aus einer anderen Origin
//!   als die App. Antwortkopf: CSP mit `sandbox` (keine Skripte, Formulare,
//!   Popups, Navigation der App), `default-src 'none'` (keine Netzanfragen),
//!   `img-src data:`. Die Oberfläche bettet es in einen `<iframe sandbox>`
//!   ohne jede Freigabe ein. Damit hat der Inhalt keine IPC-, Datei- oder
//!   Kontorechte.
//! - Dokumente liegen nur im Arbeitsspeicher, unter einer Zufallskennung,
//!   gebunden an die entsperrte Sitzung; die Sperre löscht sie.
//! - Links öffnet nur der Kern, anhand von Kennung und Nummer (nie eine von
//!   der Oberfläche gelieferte Adresse), nur `http`/`https`, im Browser des
//!   Systems.
//! - Fremde Bilder lädt der Kern nur auf ausdrücklichen Wunsch.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mailkern::html_view::{self, Link};
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, State};

use crate::{AppState, CmdResult};

/// Name des Protokolls.
pub(crate) const SCHEME: &str = "smc-html";
/// Höchstzahl gleichzeitig vorgehaltener Ansichten.
const MAX_VIEWS: usize = 4;

fn kern(e: mailkern::Error) -> String {
    e.to_string()
}

struct View {
    html: Arc<Vec<u8>>,
    links: Vec<Link>,
    session: u64,
    seq: u64,
}

/// Vorgehaltene Ansichten (Kennung → Dokument).
#[derive(Default)]
pub(crate) struct Views {
    inner: Mutex<(u64, HashMap<String, View>)>,
}

impl Views {
    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, HashMap<String, View>)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Bei der Sperre: alles verwerfen.
    pub(crate) fn clear(&self) {
        self.lock().1.clear();
    }

    fn insert(&self, token: String, html: Vec<u8>, links: Vec<Link>, session: u64) {
        let mut g = self.lock();
        g.0 += 1;
        let seq = g.0;
        if g.1.len() >= MAX_VIEWS
            && let Some(oldest) =
                g.1.iter()
                    .min_by_key(|(_, v)| v.seq)
                    .map(|(k, _)| k.clone())
        {
            g.1.remove(&oldest);
        }
        g.1.insert(
            token,
            View {
                html: Arc::new(html),
                links,
                session,
                seq,
            },
        );
    }
}

fn token() -> CmdResult<String> {
    let b = tresor::kdf::random_bytes::<16>().map_err(|_| "Interner Fehler.".to_owned())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Adresse der Ansicht je Plattform (Windows/Android: `http://<schema>.localhost`).
fn view_url(token: &str) -> String {
    if cfg!(any(windows, target_os = "android")) {
        format!("http://{SCHEME}.localhost/{token}")
    } else {
        format!("{SCHEME}://localhost/{token}")
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlView {
    /// Adresse für den `<iframe>`; `None`: keine HTML-Fassung.
    url: Option<String>,
    token: Option<String>,
    links: Vec<Link>,
    remote_images: usize,
    loaded_images: usize,
}

/// Bereitet die HTML-Ansicht einer Nachricht vor.
#[tauri::command]
pub async fn html_view(
    state: State<'_, Arc<AppState>>,
    account_id: String,
    message_id: i64,
    load_images: bool,
) -> CmdResult<HtmlView> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault
        .current_session()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let db = mailkern::store::VaultDb::new(vault.clone())
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let opened = crate::mail::open_message(&db, &account_id, message_id)
        .await?
        .ok_or_else(|| kern(mailkern::Error::MessageTooLarge))??;
    if opened.crypto.decrypt_error.is_some() {
        return Err(kern(mailkern::Error::Decryption));
    }
    let content = opened.content;
    let prepared = tauri::async_runtime::spawn_blocking(move || html_view::prepare(&content))
        .await
        .map_err(|_| "Interner Fehler.".to_owned())?
        .map_err(kern)?;
    let Some(prepared) = prepared else {
        return Ok(HtmlView {
            url: None,
            token: None,
            links: Vec::new(),
            remote_images: 0,
            loaded_images: 0,
        });
    };
    let fetched = if load_images {
        let urls = prepared.remote_urls();
        crate::cancellable(&state, html_view::fetch_images(&state.trust, &urls)).await?
    } else {
        HashMap::new()
    };
    let rendered = html_view::finish(prepared, &fetched);
    // Nur ablegen, wenn dieselbe Sitzung noch entsperrt ist.
    if !vault.is_current_session(session) {
        return Err(kern(mailkern::Error::Cancelled));
    }
    let t = token()?;
    let links = rendered.links.clone();
    state.html_views.insert(
        t.clone(),
        rendered.html.into_bytes(),
        links.clone(),
        session,
    );
    Ok(HtmlView {
        url: Some(view_url(&t)),
        token: Some(t),
        links,
        remote_images: rendered.remote_images,
        loaded_images: rendered.loaded_images,
    })
}

/// Notiz eines Termins als abgeschottete HTML-Ansicht (#173), gleiche
/// Auslieferung wie Mails (`smc-html`, CSP-Sandbox). Grundlage ist die
/// gespeicherte gültige Fassung, wie bei `dav_open_link`; Links öffnet nur
/// `dav_open_link` (die Ansicht selbst führt keine Ziele).
#[tauri::command]
pub async fn dav_event_html(state: State<'_, Arc<AppState>>, id: i64) -> CmdResult<HtmlView> {
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let session = vault
        .current_session()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let db = mailkern::store::VaultDb::new(vault.clone())
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let item =
        mailkern::store::Db::run(&db, move |c| mailkern::dav::store::item(c, id)).map_err(kern)?;
    if item.server_gone || item.collection.kind != mailkern::dav::client::CollectionKind::Calendar {
        return Err(kern(mailkern::Error::NotFound));
    }
    let raw = item.raw;
    let described =
        tauri::async_runtime::spawn_blocking(move || mailkern::dav::event_description(&raw))
            .await
            .map_err(|_| "Interner Fehler.".to_owned())?
            .map_err(kern)?;
    let Some(d) = described else {
        return Ok(HtmlView {
            url: None,
            token: None,
            links: Vec::new(),
            remote_images: 0,
            loaded_images: 0,
        });
    };
    if !vault.is_current_session(session) {
        return Err(kern(mailkern::Error::Cancelled));
    }
    let t = token()?;
    state
        .html_views
        .insert(t.clone(), d.html.into_bytes(), Vec::new(), session);
    Ok(HtmlView {
        url: Some(view_url(&t)),
        token: Some(t),
        links: Vec::new(),
        remote_images: 0,
        loaded_images: 0,
    })
}

/// Öffnet Link Nummer `number` einer Ansicht im Browser des Systems. Das
/// Ziel stammt aus dem Kern; die Oberfläche hat es vorher angezeigt.
#[tauri::command]
pub fn open_link(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    token: String,
    number: usize,
) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let vault = state
        .vault()
        .ok_or_else(|| tresor::Error::Locked.to_string())?;
    let href = {
        let g = state.html_views.lock();
        let v =
            g.1.get(&token)
                .ok_or_else(|| kern(mailkern::Error::NotFound))?;
        if !vault.is_current_session(v.session) {
            return Err(kern(mailkern::Error::Cancelled));
        }
        v.links
            .iter()
            .find(|l| l.number == number)
            .map(|l| l.href.clone())
            .ok_or_else(|| kern(mailkern::Error::NotFound))?
    };
    // Vom Kern geprüft und normalisiert (`html_view`); hier nur Web-Adressen.
    if !(href.starts_with("https://") || href.starts_with("http://")) {
        return Err(kern(mailkern::Error::InvalidInput(
            "Nur Web-Adressen werden im Browser geöffnet",
        )));
    }
    app.opener()
        .open_url(href.as_str(), None::<&str>)
        .map_err(|_| "Der Browser konnte nicht geöffnet werden.".to_owned())
}

/// Antwort des Protokolls `smc-html`. Nur bekannte Kennungen der aktuellen
/// Sitzung; sonst 404. Immer mit abschottender CSP.
pub(crate) fn respond(state: &AppState, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let not_found = || {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_SECURITY_POLICY, html_view::CSP)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Vec::new())
            .unwrap_or_default()
    };
    if request.method() != tauri::http::Method::GET {
        return not_found();
    }
    let token = request.uri().path().trim_start_matches('/');
    let Some(vault) = state.vault() else {
        return not_found();
    };
    let html = {
        let g = state.html_views.lock();
        match g.1.get(token) {
            Some(v) if vault.is_current_session(v.session) => Arc::clone(&v.html),
            _ => return not_found(),
        }
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, html_view::CSP)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CACHE_CONTROL, "no-store")
        .header("Cross-Origin-Resource-Policy", "same-site")
        .body(html.to_vec())
        .unwrap_or_else(|_| not_found())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hoechstens_vier_ansichten() {
        let v = Views::default();
        for i in 0..6 {
            v.insert(format!("t{i}"), Vec::new(), Vec::new(), 1);
        }
        let g = v.lock();
        assert_eq!(g.1.len(), MAX_VIEWS);
        assert!(!g.1.contains_key("t0") && !g.1.contains_key("t1"));
        assert!(g.1.contains_key("t5"));
        drop(g);
        v.clear();
        assert!(v.lock().1.is_empty());
    }

    #[test]
    fn adresse_je_plattform() {
        let u = view_url("abc");
        assert!(u.ends_with("/abc"));
        assert!(u.contains("smc-html"));
    }
}
