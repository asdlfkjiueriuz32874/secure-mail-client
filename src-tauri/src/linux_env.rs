//! Linux: Umgebung für WebKitGTK vor dem Start der WebView (#161).
//!
//! Auf manchen GPU-/Treiber-/Compositor-Kombinationen (gemeldet unter
//! Pop!_OS mit COSMIC) hängt die Oberfläche mit dem DMABUF-Renderer von
//! WebKitGTK immer wieder für viele Sekunden. Tauri dokumentiert als
//! Abhilfe `WEBKIT_DISABLE_DMABUF_RENDERER=1`; WebKitGTK zeichnet dann über
//! gemeinsamen Speicher (etwas mehr CPU-Last, für einen Mailclient
//! unerheblich).
//!
//! Regeln:
//! - Ist `WEBKIT_DISABLE_DMABUF_RENDERER` schon gesetzt (Nutzer, Paket,
//!   Startskript), bleibt es unverändert.
//! - Mit `SMC_WEBKIT_DMABUF=1` bleibt der DMABUF-Renderer an (zum Testen
//!   des schnelleren Pfads).
//!
//! Dies ist das einzige `unsafe` der App-Schicht (AGENTS.md §3.3).

/// Name der WebKitGTK-Variable.
pub const DISABLE_DMABUF: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
/// Eigene Variable, um den DMABUF-Renderer ausdrücklich zu behalten.
pub const KEEP_DMABUF: &str = "SMC_WEBKIT_DMABUF";

/// Soll die App `WEBKIT_DISABLE_DMABUF_RENDERER=1` setzen?
pub fn should_disable_dmabuf(current: Option<&str>, keep: Option<&str>) -> bool {
    current.is_none() && keep.map(str::trim) != Some("1")
}

/// Setzt die Variable bei Bedarf. Muss als Erstes in `main` laufen, bevor
/// irgendein weiterer Thread entsteht.
pub fn apply() {
    let current = std::env::var(DISABLE_DMABUF).ok();
    let keep = std::env::var(KEEP_DMABUF).ok();
    if should_disable_dmabuf(current.as_deref(), keep.as_deref()) {
        // SAFETY: `std::env::set_var` ist ab Rust 2024 `unsafe`, weil
        // gleichzeitiges Lesen der Umgebung aus anderen Threads (z. B. über
        // `getenv` in C-Bibliotheken) undefiniertes Verhalten wäre. `apply`
        // wird als erste Anweisung in `main` aufgerufen, bevor Tauri, Tokio,
        // GTK/WebKitGTK oder sonst ein Thread gestartet sind; der Prozess ist
        // zu diesem Zeitpunkt einfädig. Name und Wert sind feste
        // ASCII-Zeichenketten ohne `=` und NUL.
        unsafe { std::env::set_var(DISABLE_DMABUF, "1") };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nur_wenn_nicht_gesetzt_und_nicht_ausgenommen() {
        assert!(should_disable_dmabuf(None, None));
        assert!(should_disable_dmabuf(None, Some("0")));
        assert!(should_disable_dmabuf(None, Some("")));
        assert!(should_disable_dmabuf(None, Some("ja")));
        // Ausdrücklich behalten.
        assert!(!should_disable_dmabuf(None, Some("1")));
        assert!(!should_disable_dmabuf(None, Some(" 1 ")));
        // Schon gesetzt (egal welcher Wert): unverändert lassen.
        assert!(!should_disable_dmabuf(Some("1"), None));
        assert!(!should_disable_dmabuf(Some("0"), None));
        assert!(!should_disable_dmabuf(Some(""), Some("1")));
    }
}
