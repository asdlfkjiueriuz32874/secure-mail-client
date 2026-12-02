use thiserror::Error;

/// Fehler im Mail-Kern. Texte enthalten nie Passwörter oder Inhalte.
#[derive(Debug, Error)]
pub enum Error {
    #[error("Ungültige Eingabe: {0}")]
    InvalidInput(&'static str),

    #[error("Konto nicht gefunden.")]
    AccountNotFound,

    #[error("Server nicht erreichbar.")]
    Connect,

    #[error("Zeitüberschreitung bei der Verbindung.")]
    Timeout,

    #[error(
        "Das Serverzertifikat ist ungültig, unbekannt oder passt nicht zum Servernamen. Verbindung abgebrochen."
    )]
    Certificate,

    #[error("Verschlüsselte Verbindung fehlgeschlagen. Verbindung abgebrochen.")]
    Tls,

    #[error(
        "Der Server bietet kein STARTTLS an. Ohne Verschlüsselung wird keine Anmeldung gesendet."
    )]
    StartTlsUnavailable,

    #[error("Unerwartete Antwort des Servers. Verbindung abgebrochen.")]
    Protocol,

    #[error(
        "Anmeldung abgelehnt. Prüfe Benutzername und Passwort. Anbieter mit OAuth-Pflicht werden nicht unterstützt."
    )]
    LoginRejected,

    #[error("Kein Passwort für dieses Konto hinterlegt.")]
    MissingCredentials,

    #[error("Schlüsselbund des Systems nicht verfügbar.")]
    Keyring,

    #[error("Vorgang abgebrochen, weil der Tresor gesperrt wurde.")]
    Cancelled,

    #[error("Datenbankfehler: {0}")]
    Database(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
