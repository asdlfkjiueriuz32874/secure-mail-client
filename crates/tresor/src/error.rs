use thiserror::Error;

/// Fehler des Tresors. Die Texte enthalten nie Passwörter, Schlüssel oder Inhalte.
#[derive(Debug, Error)]
pub enum Error {
    #[error("Das Passwort ist falsch.")]
    WrongPassword,

    #[error("Der Hardware-Token passt nicht zu diesem Tresor.")]
    WrongToken,

    #[error("Der Tresor ist gesperrt.")]
    Locked,

    #[error("Das Entsperren wurde durch eine Sperre abgebrochen.")]
    UnlockCancelled,

    #[error("Es gibt bereits einen Tresor in diesem Verzeichnis.")]
    AlreadyExists,

    #[error("In diesem Verzeichnis gibt es keinen Tresor.")]
    NotFound,

    #[error("Das Passwort erfüllt die Mindestanforderungen nicht: {0}")]
    WeakPassword(&'static str),

    #[error("Ungültiger Wert: {0}")]
    InvalidValue(&'static str),

    #[error("Die Tresor-Kopfdatei ist beschädigt oder unbekannt.")]
    CorruptHeader,

    #[error("Die Tresor-Kopfdatei ist veraltet und passt nicht zur Datenbank.")]
    StaleHeader,

    #[error(
        "Die Erneuerung des Datenschlüssels ist unterbrochen. Bitte mit dem Master-Passwort entsperren."
    )]
    RotationPending,

    #[error("Fehler bei der Schlüsselableitung.")]
    Kdf,

    #[error("Zufallsquelle des Systems nicht verfügbar.")]
    Random,

    #[error("Datenbankfehler: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Dateisystemfehler: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
