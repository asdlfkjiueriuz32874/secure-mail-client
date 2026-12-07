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

    #[error("Die Nachricht ist zu groß.")]
    MessageTooLarge,

    #[error("Die Nachricht kann nicht gelesen werden.")]
    Unparsable,

    #[error(
        "Der Ordner wurde auf dem Server neu angelegt. Ergebnisse des alten Stands wurden verworfen."
    )]
    UidValidityChanged,

    #[error("Nachricht oder Ordner nicht gefunden.")]
    NotFound,

    #[error("OpenPGP-Schlüssel ungültig: {0}")]
    InvalidKey(&'static str),

    #[error("Der private Schlüssel ist mit einer Passphrase geschützt. Bitte Passphrase angeben.")]
    PassphraseRequired,

    #[error("Die Passphrase des Schlüssels ist falsch.")]
    WrongPassphrase,

    #[error("Für diese Nachricht ist kein passender privater Schlüssel vorhanden.")]
    NoSecretKey,

    #[error(
        "Die Nachricht konnte nicht entschlüsselt werden oder ist beschädigt. Es wird nichts angezeigt."
    )]
    Decryption,

    #[error("Für mindestens einen Empfänger gibt es keinen gültigen Schlüssel.")]
    RecipientKey,

    #[error("Kein gültiger Schlüssel für: {0}. Verschlüsselt senden ist so nicht möglich.")]
    RecipientKeys(String),

    #[error(
        "Für dieses Konto gibt es keinen gültigen eigenen Schlüssel zum Verschlüsseln oder Signieren."
    )]
    NoOwnKey,

    #[error(
        "Die Antwort bezieht sich auf eine verschlüsselte Nachricht und wird nur verschlüsselt gesendet."
    )]
    ProtectedReply,

    #[error(
        "Die Schlüsselsuche ist fehlgeschlagen (Server nicht erreichbar oder Antwort ungültig)."
    )]
    Lookup,

    #[error("Das Veröffentlichen beim Schlüsselserver ist fehlgeschlagen.")]
    Publish,

    #[error("Endgültiges Löschen muss ausdrücklich bestätigt werden.")]
    ConfirmPermanentDelete,

    #[error(
        "Der Server unterstützt kein sicheres Löschen einzelner Nachrichten (MOVE oder UIDPLUS fehlt). Es wurde nichts gelöscht."
    )]
    DeleteUnsupported,

    #[error("Verschlüsseln oder Signieren ist fehlgeschlagen.")]
    Encryption,

    #[error(
        "Der Eintrag wurde inzwischen auf dem Server geändert. Beide Fassungen werden angezeigt."
    )]
    DavConflict,

    #[error(
        "Der Eintrag wurde inzwischen auf dem Server geändert und deshalb nicht gelöscht. Es gilt die Fassung vom Server."
    )]
    DavDeleteConflict,

    #[error(
        "Der Server leitet auf eine andere Adresse um. Zugangsdaten werden nie an eine fremde Adresse gesendet; abgebrochen."
    )]
    DavRedirect,

    #[error("Auf dem Server wurden keine Kalender oder Adressbücher gefunden.")]
    DavNothingFound,

    #[error("Der Server hat die Anfrage abgelehnt (Status {0}).")]
    DavStatus(u16),

    #[error(
        "Die Sicherung lässt sich nicht öffnen: Wiederherstellungsgeheimnis falsch oder Datei verändert."
    )]
    BackupSecret,

    #[error("Die Datei ist keine gültige Sicherung dieses Programms.")]
    BackupFormat,

    #[error("Relay nicht erreichbar: {0}. Ohne Relay wird nicht direkt verbunden.")]
    RelayUnavailable(String),

    #[error("Der Relay hat das Token abgelehnt.")]
    RelayAuth,

    #[error("{0}.")]
    RelayRejected(&'static str),

    #[error("Aktualisierung: {0}.")]
    Update(&'static str),

    #[error("Datenbankfehler: {0}")]
    Database(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
