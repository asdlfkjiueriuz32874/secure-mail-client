// Schnittstelle zum Rust-Kern. Passwörter werden nur übergeben, nie gespeichert.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Status {
  initialized: boolean;
  unlocked: boolean;
  autoLockMinutes: number;
}

export type LockReason = "manual" | "inactivity" | "systemLock" | "sleep";

export const status = () => invoke<Status>("status");
export const setup = (password: string, confirm: string) =>
  invoke<void>("setup", { password, confirm });
export const unlock = (password: string) => invoke<void>("unlock", { password });

/** Hardware-Token (FIDO2 hmac-secret, PIN Pflicht) als Entsperr-Faktor. */
export interface HwTokenInfo {
  id: string;
  kind: "fido2-hmac-secret" | "otp-chalresp";
  label: string;
  device: string;
  slot: number;
}
/** `systemDialog`: Windows fragt Gerät, PIN und Berührung selbst ab. */
export const hwtokenStatus = () =>
  invoke<{ factors: HwTokenInfo[]; present: string[]; systemDialog: boolean }>("hwtoken_status");
export const hwtokenAdd = (password: string, pin: string, label: string) =>
  invoke<HwTokenInfo>("hwtoken_add", { password, pin, label });
export const hwtokenRemove = (password: string, id: string) => invoke<void>("hwtoken_remove", { password, id });
export const unlockHwtoken = (pin: string) => invoke<void>("unlock_hwtoken", { pin });
export const lock = () => invoke<void>("lock");
export const reportActivity = () => invoke<void>("report_activity");
export const setAutoLockMinutes = (minutes: number) =>
  invoke<void>("set_auto_lock_minutes", { minutes });
export const changePassword = (old: string, newPassword: string, confirm: string) =>
  invoke<void>("change_password", { old, new: newPassword, confirm });
/** #176: Datenschlüssel erneuern (Datenbank neu verschlüsselt, alle Hardware-Token entfernt). */
export const vaultRotateKey = (password: string) => invoke<void>("vault_rotate_key", { password });

// ---------------------------------------------------------------- Sicherung

export interface BackupStatus {
  hasSecret: boolean;
  lastBackup: number | null;
}

export interface BackupContents {
  accounts: number;
  keys: number;
  drafts: number;
  attachments: number;
  outbox: number;
  davItems: number;
  skipped: number;
}

export interface BackupResult {
  /** false: Dialog abgebrochen. */
  done: boolean;
  contents: BackupContents | null;
}

/** Bestätigungswort für „Master-Passwort vergessen“. */
export const RESET_WORD = "ZURÜCKSETZEN";

export const backupStatus = () => invoke<BackupStatus>("backup_status");
/** Neues Wiederherstellungsgeheimnis; wird nur dieses eine Mal geliefert. */
export const backupNewSecret = () => invoke<string>("backup_new_secret");
export const backupCreate = () => invoke<BackupResult>("backup_create");
export const backupRestore = (secret: string) => invoke<BackupResult>("backup_restore", { secret });
export const vaultReset = (confirm: string) => invoke<void>("vault_reset", { confirm });

/** Version und Build-Kennung (Release: 0.0.<Laufnummer>, run_id und Commit). */
export interface AppInfo {
  version: string;
  runId: string | null;
  commit: string | null;
}
export const appInfo = () => invoke<AppInfo>("app_info");

export const onLocked = (cb: (reason: LockReason) => void): Promise<UnlistenFn> =>
  listen<{ reason: LockReason }>("tresor-gesperrt", (e) => cb(e.payload.reason));

export const lockReasonText: Record<LockReason, string> = {
  manual: "Der Tresor wurde gesperrt.",
  inactivity: "Der Tresor wurde wegen Inaktivität gesperrt.",
  systemLock: "Der Tresor wurde gesperrt, weil das System gesperrt wurde.",
  sleep: "Der Tresor wurde nach dem Ruhezustand gesperrt.",
};

export const MIN_PASSWORD_CHARS = 12;

/** Fehlertext aus einem abgelehnten Aufruf. */
export function errorText(e: unknown): string {
  return typeof e === "string" ? e : "Unbekannter Fehler.";
}

// ---------------------------------------------------------------- Konten

export type Security = "tls" | "starttls";

export interface Account {
  id: string;
  name: string;
  email: string;
  username: string;
  imapHost: string;
  imapPort: number;
  imapSecurity: Security;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: Security;
}

export type AccountInput = Omit<Account, "id">;

export interface AddResult {
  account: Account;
  credentialsPersistent: boolean;
}

export const listAccounts = () => invoke<Account[]>("list_accounts");
/** `sinceMonths`: nur Nachrichten der letzten n Monate abgleichen (Feature 35);
 *  fehlt/null = alle. */
export const addAccount = (input: AccountInput, password: string, sinceMonths?: number | null) =>
  invoke<AddResult>("add_account", { input, password, sinceMonths: sinceMonths ?? null });
/** Umfang des Mail-Abgleichs: Stichtag (Sekunden) oder null = alle. */
export const accountSyncSinceGet = (accountId: string) => invoke<number | null>("account_sync_since_get", { accountId });
export const accountSyncSinceSet = (accountId: string, months: number | null) =>
  invoke<number | null>("account_sync_since_set", { accountId, months });
export const SYNC_MONTH_CHOICES = [1, 3, 6, 12, 24, 36] as const;
export const deleteAccount = (id: string) => invoke<void>("delete_account", { id });
/** Konto in der Liste nach oben/unten (#150). */
export const reorderAccount = (id: string, up: boolean) => invoke<void>("reorder_account", { id, up });

// #152 (Feature 41/42): Aliase und Absenderwahl
export interface Alias {
  id: number;
  accountId: string;
  email: string;
  name: string | null;
  /** Vom Relay geliefert: schreibgeschützt. */
  managed: boolean;
}
export interface Sender {
  accountId: string;
  accountName: string;
  email: string;
  /** Anzeigename im Kopf „Von“. */
  name: string;
  /** `false`: Hauptadresse des Kontos. */
  alias: boolean;
}
export interface Senders {
  senders: Sender[];
  /** Zuletzt genutzter Absender. */
  last: { accountId: string; email: string } | null;
}
export const aliasesList = (accountId: string) => invoke<Alias[]>("aliases_list", { accountId });
export const aliasSave = (accountId: string, id: number | null, email: string, name: string | null) =>
  invoke<Alias>("alias_save", { accountId, id, email, name });
export const aliasDelete = (accountId: string, id: number) => invoke<void>("alias_delete", { accountId, id });
export const sendersList = () => invoke<Senders>("senders_list");
/** Ereignis im Fenster, wenn sich Konten oder ihre Reihenfolge ändern. */
export const ACCOUNTS_CHANGED = "smc:accounts";
/** Ändert ein Konto. `password` nur bei neuem Passwort oder geändertem Server, Port oder Benutzernamen. */
export const updateAccount = (id: string, input: AccountInput, password: string | null) =>
  invoke<Account>("update_account", { id, input, password });

export interface DeletionSummary {
  messages: number;
  drafts: number;
  outboxUnsent: number;
  secretKeys: number;
}
export const accountDeletionSummary = (id: string) => invoke<DeletionSummary>("account_deletion_summary", { id });
export const testAccount = (id: string) => invoke<void>("test_account", { id });

/** Standardports je Verbindungsart. */
export const defaultPort = {
  imap: { tls: 993, starttls: 143 },
  smtp: { tls: 465, starttls: 587 },
} as const;

// ---------------------------------------------------------------- Mail

export interface Folder {
  id: number;
  name: string;
  /** Hierarchie-Trenner des Servers für Unterordner. */
  delimiter: string | null;
  displayName: string;
  specialUse: "inbox" | "sent" | "drafts" | "trash" | "junk" | "archive" | null;
  selectable: boolean;
  total: number;
  unread: number;
}

export interface MessageRow {
  id: number;
  subject: string;
  from: string;
  date: number | null;
  seen: boolean;
  flagged: boolean;
  answered: boolean;
  /** Weitergeleitet (`$Forwarded`, #152). */
  forwarded?: boolean;
  hasAttachments: boolean;
  size: number;
  state: "ok" | "too_large" | "unparsable";
  /** Einzeilige Vorschau; leer bei verschlüsselten Nachrichten. */
  preview: string;
  encrypted: boolean;
  /** Labels als Schlüsselwörter des Servers (Anzeige über labelName). */
  labels: string[];
}

export interface Label {
  name: string;
  keyword: string;
  /** Palettenfarbe nur auf diesem Gerät (Schlüssel aus davcolors.ts) oder keine. */
  color?: string | null;
}

export const labelsList = () => invoke<Label[]>("labels_list");
export const labelSetColor = (keyword: string, color: string | null) =>
  invoke<Label>("label_set_color", { keyword, color });
export const labelCreate = (name: string) => invoke<Label>("label_create", { name });
export const labelRename = (keyword: string, name: string) => invoke<Label>("label_rename", { keyword, name });
export const labelDelete = (keyword: string) => invoke<void>("label_delete", { keyword });
export const setMessageLabel = (accountId: string, folderId: number, messageIds: number[], keyword: string, on: boolean) =>
  invoke<number>("set_message_label", { accountId, folderId, messageIds, keyword, on });

export type RuleField =
  | "from"
  | "to"
  | "subject"
  | "text"
  | "folder"
  | "label"
  | "unread"
  | "read"
  /** `value`: `<Kopfzeile>|<ge|le|eq>|<Zahl>` (Feature 37). */
  | "spamScore"
  /** `value`: Kopfzeile, z. B. `X-Virus-Status`. */
  | "virus"
  /** Konto ist … (#143); `value`: Konto-ID. Grenzt die Regel ein; ohne
   *  diese Bedingung gilt die Regel für alle Konten. */
  | "account";
export interface RuleCondition {
  field: RuleField;
  value: string;
}
export type RuleAction =
  | { kind: "markRead" }
  | { kind: "label"; keyword: string }
  | { kind: "spam" }
  | { kind: "move"; folderId: number };
export interface Rule {
  id: string;
  name: string;
  enabled: boolean;
  /** Nur alte Regeln (vor #143); der Kern liefert stattdessen Konto-Bedingungen. */
  accountId?: string;
  match: "all" | "any";
  conditions: RuleCondition[];
  actions: RuleAction[];
}
export interface RuleLogEntry {
  at: number;
  rule: string;
  accountId: string;
  trigger: "new" | "manual";
  messages: number;
  error: string | null;
}
export const rulesList = () => invoke<Rule[]>("rules_list");
export const rulesSave = (rule: Rule) => invoke<Rule>("rules_save", { rule });
export const rulesDelete = (id: string) => invoke<void>("rules_delete", { id });
export const rulesReorder = (id: string, up: boolean) => invoke<void>("rules_reorder", { id, up });
export const rulesLog = () => invoke<RuleLogEntry[]>("rules_log");
export const rulesRun = (accountId: string, folderId: number) =>
  invoke<{ rules: number; messages: number; errors: number }>("rules_run", { accountId, folderId });

export interface AttachmentInfo {
  index: number;
  name: string;
  mime: string;
  size: number;
  /** Im Standardprogramm öffnbar (#153; feste Liste im Kern). */
  openable?: boolean;
}

export interface MessageView {
  subject: string;
  from: string;
  to: string;
  cc: string;
  date: number | null;
  text: string;
  truncated: boolean;
  fromHtml: boolean;
  /** Es gibt eine HTML-Fassung (abgeschottete Ansicht möglich). */
  hasHtml: boolean;
  attachments: AttachmentInfo[];
}

/** Link aus der HTML-Fassung; das Ziel wird vor dem Öffnen angezeigt. */
export interface HtmlLink {
  number: number;
  href: string;
  text: string;
  /** mailto: Adresse für das Schreibfenster. */
  mail: string | null;
}

export interface HtmlView {
  /** Adresse für den abgeschotteten Rahmen; null: keine HTML-Fassung. */
  url: string | null;
  token: string | null;
  links: HtmlLink[];
  remoteImages: number;
  loadedImages: number;
}

export const htmlView = (accountId: string, messageId: number, loadImages: boolean) =>
  invoke<HtmlView>("html_view", { accountId, messageId, loadImages });
/** Öffnet Link Nummer `number` im Browser; das Ziel bestimmt der Kern. */
export const openLink = (token: string, number: number) => invoke<void>("open_link", { token, number });

export type SignatureStatus =
  | { kind: "good"; fingerprint: string; signer: string; senderMatches: boolean }
  | { kind: "unknownKey"; issuer: string }
  | { kind: "bad"; reason: string };

export interface Crypto {
  encrypted: boolean;
  decryptError: string | null;
  signatures: SignatureStatus[];
  protectedSubject: boolean;
  inlinePgp: boolean;
  /** Inline-PGP: Text außerhalb des geschützten Blocks wurde ausgeblendet. */
  inlineOutside?: boolean;
}

/** Per Autocrypt angebotener Schlüssel des Absenders. */
export interface AutocryptOffer {
  email: string;
  fingerprint: string;
  /** Liegt schon im Schlüsselbund. */
  known: boolean;
  /** Für die Adresse gibt es schon einen anderen Schlüssel (wird nicht ersetzt). */
  otherKey: boolean;
}

export interface ReadResult {
  state: "ok" | "too_large" | "unparsable";
  view: MessageView | null;
  crypto?: Crypto | null;
  autocrypt?: AutocryptOffer | null;
}

export interface SyncReport {
  folders: number;
  newMessages: number;
  removed: number;
  resetFolders: number;
}

export interface SyncEvent {
  accountId: string;
  state: "running" | "done" | "error";
  message: string | null;
  report: SyncReport | null;
}

export const syncAccount = (accountId: string) => invoke<SyncReport>("sync_account", { accountId });
export const listFolders = (accountId: string) => invoke<Folder[]>("list_folders", { accountId });
/** Konversationen eines Ordners (Feature 33): `[Nachricht, Wurzel]` für
 *  Nachrichten, deren Wurzel eine andere ist. */
export interface MessageThreads {
  links: [number, number][];
  /** Noch nicht berechnete Nachrichten (nächster Abruf). */
  pending: number;
}
export const messageThreads = (accountId: string, folderId: number) =>
  invoke<MessageThreads>("message_threads", { accountId, folderId });
/** Konversationsansicht (Einstellung, Standard aus). */
export const conversationViewGet = () => invoke<boolean>("conversation_view_get");
export const conversationViewSet = (on: boolean) => invoke<boolean>("conversation_view_set", { on });
/** Konversationen anfangs aufgeklappt (Einstellung, Standard zugeklappt, #136). */
export const conversationExpandGet = () => invoke<boolean>("conversation_expand_get");
export const conversationExpandSet = (on: boolean) => invoke<boolean>("conversation_expand_set", { on });
/** Zeile im gemeinsamen Posteingang (Feature 39). */
export interface UnifiedRow extends MessageRow {
  accountId: string;
  folderId: number;
}
export const listUnifiedInbox = (offset = 0, limit = 200) =>
  invoke<UnifiedRow[]>("list_unified_inbox", { offset, limit });
export interface Favorite {
  accountId: string;
  folderId: number;
}
export const favoritesGet = () => invoke<Favorite[]>("favorites_get");
export const favoritesSet = (favorites: Favorite[]) => invoke<Favorite[]>("favorites_set", { favorites });
/** Gewählte Kontofarben (Schlüssel der Palette) je Konto. */
export const accountColorsGet = () => invoke<Record<string, string>>("account_colors_get");
export const accountColorSet = (accountId: string, color: string | null) =>
  invoke<Record<string, string>>("account_color_set", { accountId, color });
/** Nur einen Ordner abgleichen. */
export const syncFolder = (accountId: string, folderId: number) =>
  invoke<SyncReport>("sync_folder", { accountId, folderId });
/** Alle Nachrichten eines Ordners als gelesen markieren (Anzahl geänderter). */
export const markFolderRead = (accountId: string, folderId: number) =>
  invoke<number>("mark_folder_read", { accountId, folderId });
export const listMessages = (accountId: string, folderId: number, offset = 0, limit = 200) =>
  invoke<MessageRow[]>("list_messages", { accountId, folderId, offset, limit });
export const readMessage = (accountId: string, messageId: number) =>
  invoke<ReadResult>("read_message", { accountId, messageId });
// ---------------------------------------------------------------- Reaktionen (#165)

/** Wählbare Reaktionen (wie Outlook). Der Kern nimmt nur diese an. */
export const REACTIONS: readonly { emoji: string; label: string }[] = [
  { emoji: "👍", label: "Gefällt mir" },
  { emoji: "❤️", label: "Herz" },
  { emoji: "🎉", label: "Feiern" },
  { emoji: "😆", label: "Lachen" },
  { emoji: "😮", label: "Überrascht" },
  { emoji: "😢", label: "Traurig" },
];
export interface Reaction {
  emoji: string;
  /** „Name <adresse>“ bzw. nur die Adresse. */
  from: string;
  own: boolean;
  /** Eigene Reaktion, vom Server noch nicht angenommen. */
  pending: boolean;
  date: number | null;
}
export interface Reactions {
  /** Reagieren möglich (Message-ID, Antwortadresse, kein `x-ms-reactions: disallow`). */
  allowed: boolean;
  items: Reaction[];
}
export const messageReactions = (accountId: string, messageId: number) =>
  invoke<Reactions>("message_reactions", { accountId, messageId });
/** Reaktion an den Absender (über den Postausgang). */
export const reactToMessage = (accountId: string, messageId: number, emoji: string) =>
  invoke<number>("react_to_message", { accountId, messageId, emoji });

export const onSync = (cb: (e: SyncEvent) => void): Promise<UnlistenFn> =>
  listen<SyncEvent>("abgleich", (e) => cb(e.payload));

// ---------------------------------------------------------------- Senden

export interface DraftInput {
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  body: string;
  /** Lokale Nachricht, auf die geantwortet wird; Bezüge setzt der Kern. */
  replyTo: number | null;
  /** Gespeicherter Entwurf; der Kern entfernt ihn nach dem Ablegen im Postausgang. */
  draftId: number | null;
  encrypt: boolean;
  sign: boolean;
  /** HTML aus dem Editor; `null` bei „Nur Text“. Der Kern bereinigt es
   *  (Allowlist) und erzeugt daraus die Textfassung. */
  html: string | null;
  /** Weitergeleitete lokale Nachricht; Anhänge holt der Kern. */
  forwardOf?: number | null;
  forwardAttachments?: boolean;
  /** Im Tresor abgelegte Anhänge (aus `pickAttachments`). */
  attachmentIds?: number[];
  /** Gewählter Absender (#152): Konto und Adresse (Hauptadresse oder Alias).
   *  Ohne Angabe: Hauptadresse des Kontos. Der Kern prüft die Zuordnung. */
  fromAccount?: string | null;
  fromEmail?: string | null;
}

/** Entwurfsinhalt (Empfängerfelder als eingegebener Text). */
export interface DraftFields {
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  encrypt: boolean;
  sign: boolean;
  /** HTML aus dem Editor; `null` bei „Nur Text“. */
  html: string | null;
}

export interface AttachmentRef {
  id: number;
  name: string;
  mime: string;
  size: number;
}

export interface StoredDraft extends DraftFields {
  id: number;
  attachments?: AttachmentRef[];
  replyTo: number | null;
  /** Antwort auf eine verschlüsselte Nachricht. */
  protected: boolean;
  updated: number;
  /** Arbeitskopie eines Entwurfs vom Server (#193). */
  server?: boolean;
  /** Server-Arbeitskopie ohne eigene Änderung. */
  pristine?: boolean;
}

export interface DraftSummary {
  id: number;
  to: string;
  subject: string;
  protected: boolean;
  updated: number;
  /** Geänderte Arbeitskopie eines Entwurfs vom Server (#193). */
  server?: boolean;
}

export type KeyProblem = "missing" | "revoked" | "expired" | "weak" | "noEncryption";

export interface RecipientKey {
  email: string;
  fingerprint: string | null;
  problem: KeyProblem | null;
}

export interface KeyCheck {
  canEncrypt: boolean;
  canSign: boolean;
  recipients: RecipientKey[];
}

export type OutboxStatus = "queued" | "sending" | "accepted" | "unclear" | "rejected";

export interface OutboxItem {
  id: number;
  subject: string;
  recipients: number;
  status: OutboxStatus;
  sentCopy: boolean;
  error: string | null;
  created: number;
}

export interface ReplyInfo {
  replyTo: string[];
  others: string[];
  subject: string;
  messageId: string | null;
  references: string[];
  quote: string;
  from: string;
  date: number | null;
  /** Original war verschlüsselt: Antwort nur verschlüsselt. */
  encrypted: boolean;
}

// Etappe 12: Verschlüsselung und Weiterleiten
export interface CryptoPrefs {
  autoEncrypt: boolean;
  searchEncrypted: boolean;
  pendingCopies: number;
}
export const cryptoPreferencesGet = () => invoke<CryptoPrefs>("crypto_preferences_get");
export const cryptoPreferencesSet = (autoEncrypt: boolean, searchEncrypted: boolean) =>
  invoke<CryptoPrefs>("crypto_preferences_set", { autoEncrypt, searchEncrypted });

/** Neues Schlüsselpaar für ein Konto (Ed25519/Cv25519, 3 Jahre gültig). */
export const generateKey = (accountId: string) => invoke<KeyInfo>("generate_key", { accountId });
/** Export in eine Datei (Systemdialog im Kern); privat nur mit Passphrase. false: abgebrochen. */
export const exportKey = (fingerprint: string, secret: boolean, passphrase: string | null = null) =>
  invoke<boolean>("export_key", { fingerprint, secret, passphrase });
export const autocryptGet = () => invoke<boolean>("autocrypt_get");
export const autocryptSet = (enabled: boolean) => invoke<void>("autocrypt_set", { enabled });
/** Angebotenen Autocrypt-Schlüssel einer Nachricht übernehmen (nach Bestätigung). */
export const autocryptImport = (accountId: string, messageId: number) =>
  invoke<KeyInfo>("autocrypt_import", { accountId, messageId });

export interface ForwardInfo {
  subject: string;
  quote: string;
  from: string;
  /** Original war verschlüsselt: Weiterleitung nur verschlüsselt. */
  encrypted: boolean;
  attachments: { index: number; name: string; mime: string; size: number }[];
}
export const forwardInfo = (accountId: string, messageId: number) =>
  invoke<ForwardInfo>("forward_info", { accountId, messageId });

// Etappe 14: Anhänge, Adressvorschläge, Tray und Autostart
/** Systemdialog im Kern; legt gewählte Dateien im Tresor ab. */
export const pickAttachments = (accountId: string) => invoke<AttachmentRef[]>("pick_attachments", { accountId });
export const removeAttachment = (accountId: string, id: number) =>
  invoke<void>("remove_attachment", { accountId, id });
export interface AddressSuggestion {
  name: string;
  email: string;
}
export const suggestAddresses = (query: string) => invoke<AddressSuggestion[]>("suggest_addresses", { query });
export const autostartGet = () => invoke<boolean>("autostart_get");
export const autostartSet = (on: boolean) => invoke<boolean>("autostart_set", { on });
export const trayAvailable = () => invoke<boolean>("tray_available");
/** HTML-Fassung standardmäßig anzeigen (Feature 31, Standard aus). */
export const htmlDefaultGet = () => invoke<boolean>("html_default_get");
/** Schriftfarbe markierter Nachrichten in der Liste (#169); "none" = normal. */
export type FlagColor = "none" | "red" | "orange" | "green" | "blue" | "purple";
export const flagColorGet = () => invoke<FlagColor>("flag_color_get");
export const flagColorSet = (color: FlagColor) => invoke<FlagColor>("flag_color_set", { color });
/** Arbeitszeit im Kalender (#171): Minuten seit Mitternacht, Tage 1 = Mo … 7 = So. */
export interface WorkHours {
  enabled: boolean;
  start: number;
  end: number;
  days: number[];
}
export const workHoursGet = () => invoke<WorkHours>("work_hours_get");
export const workHoursSet = (hours: WorkHours) => invoke<WorkHours>("work_hours_set", { hours });
export const htmlDefaultSet = (on: boolean) => invoke<boolean>("html_default_set", { on });
/** Standardansicht des Kalenders (#157), im Tresor. */
export type CalendarView = "month" | "week" | "day";
export const calendarViewGet = () => invoke<CalendarView>("calendar_view_get");
export const calendarViewSet = (view: CalendarView) => invoke<CalendarView>("calendar_view_set", { view });
/** Vorbelegung aus einem mailto-Link (im Kern geprüft). */
export interface MailtoDraft {
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  /** Verworfene Felder, z. B. „attach“. */
  ignored: string[];
}
/** Wartenden mailto-Link abholen (nur entsperrt, sonst null). */
export const mailtoTake = () => invoke<MailtoDraft | null>("mailto_take");
export const onMailto = (cb: () => void): Promise<UnlistenFn> => listen("mailto", () => cb());
export interface DefaultMailInfo {
  platform: "macos" | "windows" | "linux";
  registered: boolean | null;
  canRegister: boolean;
}
export const mailtoStatus = () => invoke<DefaultMailInfo>("mailto_status");
export const mailtoRegisterDefault = () => invoke<void>("mailto_register_default");
/** Verweildauer bis „gelesen“ in Sekunden (1, 2, 3 oder 5; Standard 3). */
export const READ_AFTER_CHOICES = [1, 2, 3, 5] as const;
export const readAfterGet = () => invoke<number>("read_after_get");
export const readAfterSet = (seconds: number) => invoke<number>("read_after_set", { seconds });

/** Aktualisierung beim Start (Feature 28). */
export type UpdateState =
  | { state: "idle" | "unsupported" | "off" | "checking" | "current" }
  | { state: "downloading" | "ready" | "manual"; version: string }
  | { state: "failed"; version: string; reason: string }
  | { state: "error"; reason: string };
export interface UpdateInfo {
  /** Beim Start nach Updates suchen (Standard an). */
  enabled: boolean;
  status: UpdateState;
}
export const updateStatus = () => invoke<UpdateInfo>("update_status");
export const updateSetEnabled = (enabled: boolean) => invoke<UpdateInfo>("update_set_enabled", { enabled });
/** Neustart; installiert das bereitliegende Update. */
export const updateRestart = () => invoke<void>("update_restart");
/** Debian-Paket mit dem Paketinstaller des Systems öffnen. */
export const updateOpenPackage = () => invoke<void>("update_open_package");
export const onUpdate = (cb: (s: UpdateState) => void): Promise<UnlistenFn> =>
  listen<UpdateState>("aktualisierung", (e) => cb(e.payload));

// Etappe 15: Verschieben, Archivieren, Markieren, Signatur
/** Ordner anlegen (IMAP CREATE); `parentFolderId` null = oberste Ebene. */
export const createFolder = (accountId: string, parentFolderId: number | null, name: string) =>
  invoke<number>("create_folder", { accountId, parentFolderId, name });
/** Ordner umbenennen (IMAP RENAME; Unterordner wandern mit). */
export const renameFolder = (accountId: string, folderId: number, name: string) =>
  invoke<void>("rename_folder", { accountId, folderId, name });
/** Vor dem Löschen: Zahl der Nachrichten laut Server. */
export const folderDeleteCheck = (accountId: string, folderId: number) =>
  invoke<number>("folder_delete_check", { accountId, folderId });
/** Ordner samt Nachrichten löschen; `confirmed` = bestätigte Nachrichtenzahl. */
export const deleteFolder = (accountId: string, folderId: number, confirmed: number) =>
  invoke<void>("delete_folder", { accountId, folderId, confirmed });
export const moveMessages = (accountId: string, folderId: number, messageIds: number[], targetFolderId: number) =>
  invoke<number>("move_messages", { accountId, folderId, messageIds, targetFolderId });
export const archiveMessages = (accountId: string, folderId: number, messageIds: number[]) =>
  invoke<number>("archive_messages", { accountId, folderId, messageIds });
export const setMessageFlag = (accountId: string, folderId: number, messageIds: number[], flag: "flagged" | "seen", on: boolean) =>
  invoke<number>("set_message_flag", { accountId, folderId, messageIds, flag, on });
export const accountSignatureGet = (accountId: string) => invoke<string>("account_signature_get", { accountId });
export const accountSignatureSet = (accountId: string, text: string) =>
  invoke<void>("account_signature_set", { accountId, text });

/** Betreff verschlüsselter Nachrichten außen verbergen (je Konto, Standard aus). */
export const accountProtectSubjectGet = (accountId: string) =>
  invoke<boolean>("account_protect_subject_get", { accountId });
export const accountProtectSubjectSet = (accountId: string, on: boolean) =>
  invoke<void>("account_protect_subject_set", { accountId, on });

export const sendMessage = (accountId: string, draft: DraftInput) =>
  invoke<number>("send_message", { accountId, draft });
export const listOutbox = (accountId: string) => invoke<OutboxItem[]>("list_outbox", { accountId });
export const resendOutbox = (accountId: string, id: number) => invoke<void>("resend_outbox", { accountId, id });
export const discardOutbox = (accountId: string, id: number) => invoke<void>("discard_outbox", { accountId, id });
export const replyInfo = (accountId: string, messageId: number) =>
  invoke<ReplyInfo>("reply_info", { accountId, messageId });
/** Ergebnis eines Löschauftrags. */
export type DeleteOutcome = { kind: "movedToTrash"; count: number } | { kind: "deleted"; count: number };

/** Löscht Nachrichten: in den Papierkorb, oder endgültig (`permanent`, nur nach Bestätigung). */
/** Treffer der lokalen Suche: Zeile plus Fundort und Ausschnitt. */
export interface SearchHit extends MessageRow {
  accountId: string;
  folderId: number;
  folder: string;
  /** Fundstellen zwischen \u0002 und \u0003; leer bei verschlüsselten Nachrichten. */
  snippet: string;
}

export interface SearchResult {
  hits: SearchHit[];
  /** Noch nicht indizierte Nachrichten (Treffer können fehlen). */
  pending: number;
}

/** Lokale Volltextsuche. Ohne Konto: alle Konten; mit Ordner nur dieser Ordner. */
export const searchMessages = (query: string, accountId: string | null, folderId: number | null) =>
  invoke<SearchResult>("search_messages", { query, accountId, folderId });
/** Server-Suche (IMAP) in genau einem Ordner; Ziel vorher anzeigen. */
export const serverSearch = (query: string, accountId: string, folderId: number) =>
  invoke<SearchResult>("server_search", { query, accountId, folderId });

export const deleteMessages = (accountId: string, folderId: number, messageIds: number[], permanent: boolean) =>
  invoke<DeleteOutcome>("delete_messages", { accountId, folderId, messageIds, permanent });
export const listDrafts = (accountId: string) => invoke<DraftSummary[]>("list_drafts", { accountId });
export const openDraft = (accountId: string, id: number) => invoke<StoredDraft>("open_draft", { accountId, id });
export const saveDraft = (
  accountId: string,
  id: number | null,
  replyTo: number | null,
  draft: DraftFields,
  forwardOf: number | null = null,
  attachments: number[] | null = null,
) =>
  invoke<number>("save_draft", { accountId, id, replyTo, forwardOf, attachments, draft });
export const deleteDraft = (accountId: string, id: number) => invoke<void>("delete_draft", { accountId, id });
/** #193: Entwurf aus dem IMAP-Entwurfsordner als Arbeitskopie öffnen. */
export const editServerDraft = (accountId: string, messageId: number) =>
  invoke<StoredDraft>("edit_server_draft", { accountId, messageId });
/** #193: Arbeitskopie als neue Fassung auf den Server legen (sendet nichts). */
export const saveServerDraft = (
  accountId: string,
  id: number,
  addresses: { to: string[]; cc: string[]; bcc: string[]; fromEmail: string | null },
) => invoke<void>("save_server_draft", { accountId, id, addresses });
export const checkRecipients = (accountId: string, addresses: string[]) =>
  invoke<KeyCheck>("check_recipients", { accountId, addresses });
/** Der Server hat eine Nachricht abgelehnt (#152). */
export const onSendRejected = (cb: (e: { accountId: string; accountName: string }) => void): Promise<UnlistenFn> =>
  listen<{ accountId: string; accountName: string }>("versand-abgelehnt", (e) => cb(e.payload));
export const onOutbox = (cb: (accountId: string) => void): Promise<UnlistenFn> =>
  listen<{ accountId: string }>("postausgang", (e) => cb(e.payload.accountId));

// ---------------------------------------------------------------- Anhänge

export interface ExportResult {
  saved: boolean;
  path: string | null;
}

/** Speichert einen Anhang. Den Zielpfad wählt der Nutzer im Systemdialog. */
export const exportAttachment = (accountId: string, messageId: number, index: number) =>
  invoke<ExportResult>("export_attachment", { accountId, messageId, index });
/** Anhang im Standardprogramm öffnen (#153). Nur nach ausdrücklicher
 *  Bestätigung in der Oberfläche; der Kern legt eine Kopie im App-Ordner ab
 *  (gelöscht beim Sperren und Beenden). */
export const openAttachment = (accountId: string, messageId: number, index: number) =>
  invoke<void>("open_attachment", { accountId, messageId, index });

// ---------------------------------------------------------------- OpenPGP-Schlüssel

export type KeyStatus = "valid" | "revoked" | "expired" | "weak";

export interface KeyInfo {
  fingerprint: string;
  userIds: string[];
  emails: string[];
  algorithm: string;
  created: number;
  expires: number | null;
  status: KeyStatus;
  canEncrypt: boolean;
  canSign: boolean;
  problems: string[];
}

export interface StoredKey extends KeyInfo {
  secret: boolean;
  accountId: string | null;
}

export type ImportAction = "added" | "updated" | "unchanged" | "rejected";

export interface ImportResult {
  fingerprint: string | null;
  action: ImportAction;
  secret: boolean;
  info: KeyInfo | null;
  message: string | null;
}

export interface ImportOutcome {
  needsPassphrase: boolean;
  cancelled: boolean;
  results: ImportResult[];
}

export const listKeys = () => invoke<StoredKey[]>("list_keys");
export const importKeysText = (text: string, passphrase: string | null, accountId: string | null) =>
  invoke<ImportOutcome>("import_keys_text", { text, passphrase, accountId });
export const importKeysFile = (accountId: string | null) => invoke<ImportOutcome>("import_keys_file", { accountId });
export const importKeysPending = (passphrase: string) => invoke<ImportOutcome>("import_keys_pending", { passphrase });
export const cancelKeyImport = () => invoke<void>("cancel_key_import");
export const deleteKey = (fingerprint: string) => invoke<void>("delete_key", { fingerprint });

export type KeySource = "wkd" | "keyserver";

/** Online gefundener Schlüssel (nur öffentlicher Teil). */
export interface FoundKey extends KeyInfo {
  sources: KeySource[];
  /** Bereits im Tresor. */
  stored: boolean;
}

export interface PublishStatus {
  fingerprint: string;
  /** Adresse → unpublished | pending | published | revoked */
  addresses: Record<string, string>;
}

/** Sucht im WKD der Domain und bei keys.openpgp.org. Nur auf Nutzeraktion. */
export const lookupKeys = (email: string) => invoke<FoundKey[]>("lookup_keys", { email });
/** Übernimmt einen Schlüssel aus der letzten Suche. */
export const importFoundKey = (fingerprint: string) => invoke<ImportOutcome>("import_found_key", { fingerprint });
/** Veröffentlicht den eigenen öffentlichen Schlüssel eines Kontos bei keys.openpgp.org. */
export const publishKey = (accountId: string) => invoke<PublishStatus>("publish_key", { accountId });
/** Konto des offenen Verfassen-Fensters: abgelegte Dateien werden Anhänge. */
export const setComposeDrop = (accountId: string | null) => invoke<void>("set_compose_drop", { accountId });
export const onAttachmentsDropped = (
  cb: (e: { accountId: string; attachments: AttachmentRef[]; errors: string[] }) => void,
): Promise<UnlistenFn> =>
  listen<{ accountId: string; attachments: AttachmentRef[]; errors: string[] }>("anhaenge-abgelegt", (e) => cb(e.payload));
/** Dateien werden über das Fenster gezogen (true) oder nicht mehr (false). */
export const onFileDrag = (cb: (over: boolean) => void): Promise<UnlistenFn> =>
  Promise.all([
    listen("tauri://drag-enter", () => cb(true)),
    listen("tauri://drag-over", () => cb(true)),
    listen("tauri://drag-leave", () => cb(false)),
    listen("tauri://drag-drop", () => cb(false)),
  ]).then((fs) => () => fs.forEach((f) => f()));
export const setKeyDrop = (enabled: boolean) => invoke<void>("set_key_drop", { enabled });
export const onKeysDropped = (cb: (e: { results: ImportResult[]; errors: string[] }) => void): Promise<UnlistenFn> =>
  listen<{ results: ImportResult[]; errors: string[] }>("schluessel-abgelegt", (e) => cb(e.payload));

// ---------------------------------------------------------------- Oberfläche

/** Darstellung; liegt in der App-Konfiguration (nicht im Tresor). */
export interface UiPreferences {
  theme: "system" | "light" | "dark";
  listWidth: number;
  readerCollapsed: boolean;
}
export const uiPreferencesGet = () => invoke<UiPreferences>("ui_preferences_get");
export const uiPreferencesSet = (prefs: UiPreferences) => invoke<UiPreferences>("ui_preferences_set", { prefs });

/** Zuletzt gewählte Nachricht; liegt im Tresor. */
export interface UiSelection {
  accountId: string;
  folderId: number;
  messageId: number | null;
  /** Gemeinsamer Posteingang war geöffnet (Feature 39). */
  unified?: boolean;
}
export const uiSelectionGet = () => invoke<UiSelection | null>("ui_selection_get");
export const uiSelectionSet = (selection: UiSelection) => invoke<void>("ui_selection_set", { selection });

// ---------------------------------------------------------------------------
// Kalender und Kontakte (CalDAV/CardDAV)

export interface DavAccount {
  id: string;
  name: string;
  url: string;
  username: string;
  lastSync: number | null;
  /** Abgleich-Takt in Minuten (1, 5, 10, 30, 60; Abos: REFRESH_MINUTES). */
  syncMinutes: number;
  /** Abonnierter Kalender (iCal-Adresse, nur lesbar). */
  subscription: boolean;
}

export const SYNC_MINUTES = [1, 5, 10, 30, 60] as const;
/** Aktualisierungs-Takte für abonnierte Kalender. */
export const REFRESH_MINUTES = [15, 30, 60, 180, 360, 1440] as const;

/** Text zu einem Takt in Minuten. */
export function intervalLabel(m: number): string {
  if (m === 1) return "jede Minute";
  if (m < 60) return `alle ${m} Minuten`;
  if (m === 60) return "jede Stunde";
  if (m === 1440) return "einmal am Tag";
  return `alle ${m / 60} Stunden`;
}

/** Ergebnis einer lokalen Änderung. */
export type Outcome = "sent" | "merged" | "queued" | "saved";
export type Pending = "create" | "update" | "delete";

export interface DavAddResult {
  account: DavAccount;
  collections: number;
  credentialsPersistent: boolean;
}

export interface DavCollection {
  id: number;
  accountId: string;
  kind: "calendar" | "addressbook";
  name: string;
  /** `#rrggbb` vom Server oder null. */
  color: string | null;
  /** Auf diesem Gerät gewählte Palettenfarbe (Feature 29) oder null. */
  colorKey?: string | null;
  enabled: boolean;
  count: number;
  /** Nur auf diesem Gerät (kein Server). */
  local: boolean;
  /** Nur lesbar (abonnierter Kalender). */
  readonly: boolean;
}

export interface EventOccurrence {
  itemId: number;
  collectionId: number;
  title: string;
  location: string;
  /** Sekunden seit 1970; ganztägig: Mitternacht Ortszeit. */
  start: number;
  end: number;
  allDay: boolean;
  recurring: boolean;
  /** Wiederholung nur teilweise darstellbar. */
  partial: boolean;
  conflict: boolean;
  /** Lokale Änderung wartet auf den Server. */
  pending: boolean;
}

export interface ContactRow {
  id: number;
  collectionId: number;
  name: string;
  subtitle: string;
  conflict: boolean;
  pending: boolean;
}

export interface EventView {
  summary: string;
  location: string;
  description: string;
  allDay: boolean;
  start: number;
  end: number;
  /** Ganztägig `YYYY-MM-DD`, Ende exklusiv. */
  startDate: string | null;
  endDate: string | null;
  recurring: boolean;
  /** Wiederholung (nur wiederkehrende Termine); `rule` null bei fremden, komplexeren Regeln. */
  recurrence?: RecurrenceInfo | null;
  /** Web-Adressen aus der Notiz (vom Kern geprüft); Öffnen über `davOpenLink`.
   *  Eintrag `n - 1` gehört zur Markierung `[n]` der HTML-Ansicht (#173); leer,
   *  wenn diese Nummer keine Web-Adresse ist. */
  links?: string[];
  /** Notiz liegt auch als HTML vor (`X-ALT-DESC`, #173). */
  htmlDescription?: boolean;
  /** Erinnerung des Termins. */
  alarm?: AlarmChoice;
  /** Organisator und Teilnehmer mit Status (leer ohne Teilnehmer). */
  organizer?: IcsPerson | null;
  attendees?: IcsPerson[];
}

export type EntryKind = "home" | "work" | "cell" | "other";
export interface ContactEntry {
  kind: EntryKind;
  value: string;
}

export interface ContactView {
  fullName: string;
  given: string;
  family: string;
  org: string;
  emails: ContactEntry[];
  phones: ContactEntry[];
  note: string;
  keys: ContactKeyView[];
}

/** OpenPGP-Schlüssel eines Kontakts (vCard KEY). */
export interface ContactKeyView {
  index: number;
  openpgp: boolean;
  fingerprint: string | null;
  userIds: string[];
  emails: string[];
  uri: string | null;
  secret: boolean;
}

interface ItemCommon {
  id: number;
  collectionId: number;
  /** Offene lokale Änderung (wartet auf den Server). */
  pending: Pending | null;
  pendingError: string | null;
}

/** `server`: gültige Fassung, bei Konflikt die Serverfassung (null: dort gelöscht);
 *  `mine`: eigene Fassung, die nicht automatisch zusammengeführt werden konnte. */
export type ItemView =
  | (ItemCommon & { kind: "event"; server: EventView | null; mine: EventView | null })
  | (ItemCommon & { kind: "contact"; server: ContactView | null; mine: ContactView | null });

export interface SaveResult {
  id: number;
  outcome: Outcome;
}

/** Hinweistext zum Ergebnis einer Änderung (leer: nichts zu melden). */
export function outcomeText(o: Outcome): string {
  if (o === "merged") return "Mit Änderungen vom Server zusammengeführt und gespeichert.";
  if (o === "queued") return "Server nicht erreichbar: Die Änderung ist vorgemerkt und wird automatisch gesendet.";
  return "";
}

// ---------------------------------------------------------------------------
// Etappe 10: nur auf diesem Gerät, Dubletten, ICS-Import, Einladungen

export const davLocalGet = () => invoke<boolean>("dav_local_get");
export const davLocalSet = (on: boolean) => invoke<void>("dav_local_set", { on });

export interface ContactMatch {
  id: number;
  collectionId: number;
  name: string;
  /** Name des Adressbuchs. */
  collection: string;
}
export const davContactsWithEmail = (email: string) =>
  invoke<ContactMatch[]>("dav_contacts_with_email", { email });

export interface IcsPerson {
  email: string;
  name: string;
  status: string;
  /** Automatisch übernommene Antwort: gültig signiert oder nicht. */
  via?: "signed" | "unsigned";
}
export interface IcsEvent {
  index: number;
  uid: string;
  summary: string;
  location: string;
  description: string;
  allDay: boolean;
  start: number;
  end: number;
  startDate: string | null;
  endDate: string | null;
  recurring: boolean;
  organizer: IcsPerson | null;
  attendees: IcsPerson[];
  moreAttendees: number;
  /** Schon in diesen Kalendern (gleiche UID). */
  existing: { id: number; collectionId: number; collection: string }[];
}
export interface IcsPreview {
  method: string | null;
  events: IcsEvent[];
  skipped: number;
  /** Adresse, unter der dieses Konto eingeladen ist (beantwortbar). */
  invitedAs: string | null;
  cancelled: boolean;
  inviteCalendar: number | null;
}
export type InviteResponse = "accepted" | "tentative" | "declined";

export const icsPreview = (accountId: string, messageId: number, index: number) =>
  invoke<IcsPreview>("ics_preview", { accountId, messageId, index, tz: localZone() });
export const icsImport = (accountId: string, messageId: number, index: number, collectionId: number, selected: number[]) =>
  invoke<{ imported: number; queued: number }>("ics_import", { accountId, messageId, index, collectionId, selected });
export const inviteRespond = (
  accountId: string,
  messageId: number,
  index: number,
  response: InviteResponse,
  collectionId: number | null,
) =>
  invoke<{ stored: Outcome | null; encrypted: boolean }>("invite_respond", {
    accountId,
    messageId,
    index,
    response,
    collectionId,
  });
export const inviteCalendarGet = (accountId: string) => invoke<number | null>("invite_calendar_get", { accountId });
export const inviteCalendarSet = (accountId: string, collectionId: number | null) =>
  invoke<void>("invite_calendar_set", { accountId, collectionId });

/** Kalenderanhang? (Typ oder Dateiendung, wie im Kern) */
export function isCalendarAttachment(name: string, mime: string): boolean {
  const m = mime.toLowerCase();
  return m === "text/calendar" || m === "application/ics" || name.toLowerCase().endsWith(".ics");
}

export interface EventInput {
  summary: string;
  location: string;
  description: string;
  allDay: boolean;
  start: number;
  end: number;
  /** Ganztägig: `YYYY-MM-DD`, Ende inklusiv. */
  startDate: string | null;
  endDate: string | null;
  /** Teilnehmeradressen; fehlt = unverändert. Beim Speichern erhält jeder
   *  Teilnehmer eine Einladung (entfernte eine Absage). */
  attendees?: string[];
  /** Mailkonto für die Einladungen (neue Termine). */
  organizerAccount?: string | null;
  /** Wiederkehrende Termine: ganze Serie oder nur ein Vorkommen (Beginn wie angezeigt). */
  scope?: EditScope;
  /** Wiederholung setzen oder entfernen; fehlt = unverändert (nur ganze Serie). */
  recurrence?: RecurrenceChange;
  /** Zeitzone (IANA) für Serien und Vorkommen. */
  tz?: string;
  /** Erinnerung; fehlt = unverändert. */
  alarm?: AlarmChoice;
}

/** Feature 36: Serientermine. */
export type RecurrenceFreq = "daily" | "weekly" | "monthly" | "yearly";
export type RecurrenceEnd = { kind: "never" } | { kind: "until"; date: string } | { kind: "count"; count: number };
export interface Recurrence {
  freq: RecurrenceFreq;
  /** 1–99 */
  interval: number;
  end: RecurrenceEnd;
}
export interface RecurrenceInfo {
  rule: Recurrence | null;
  /** Geänderte oder abgesagte Einzeltermine vorhanden. */
  exceptions: boolean;
}
export type EditScope = { kind: "series" } | { kind: "occurrence"; start: number };
export type RecurrenceChange = { kind: "none" } | { kind: "set"; rule: Recurrence };
export const RECURRENCE_FREQS: { id: RecurrenceFreq; label: string; unit: [string, string] }[] = [
  { id: "daily", label: "Täglich", unit: ["Tag", "Tage"] },
  { id: "weekly", label: "Wöchentlich", unit: ["Woche", "Wochen"] },
  { id: "monthly", label: "Monatlich", unit: ["Monat", "Monate"] },
  { id: "yearly", label: "Jährlich", unit: ["Jahr", "Jahre"] },
];

export interface ContactInput {
  given: string;
  family: string;
  org: string;
  emails: ContactEntry[];
  phones: ContactEntry[];
  note: string;
  /** Schlüssel: null = unverändert; sonst vorhandene behalten (`keep`) oder
   *  aus dem Schlüsselbund (`fingerprint`). */
  keys?: { keep?: number; fingerprint?: string }[] | null;
}

export interface DavSyncEvent {
  accountId: string;
  state: "running" | "done" | "error";
  message: string | null;
}

/** IANA-Zeitzone des Systems (für Ortszeit im Kern). */
export const localZone = (): string => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";

export const davListAccounts = () => invoke<DavAccount[]>("dav_list_accounts");
export const davAddAccount = (name: string, url: string, username: string, password: string) =>
  invoke<DavAddResult>("dav_add_account", { name, url, username, password });
export const davSubscribe = (name: string, url: string, minutes: number) =>
  invoke<{ account: DavAccount; events: number; skipped: number }>("dav_subscribe", { name, url, minutes });
export const davDeleteAccount = (id: string) => invoke<void>("dav_delete_account", { id });
export const davSync = (id: string) => invoke<{ collections: number; changed: number; removed: number; sent: number; conflicts: number }>("dav_sync", { id });
export const davListCollections = () => invoke<DavCollection[]>("dav_list_collections");
export const davSetCollectionEnabled = (id: number, enabled: boolean) =>
  invoke<void>("dav_set_collection_enabled", { id, enabled });
/** Farbe einer Sammlung auf diesem Gerät; `null` = Ausgangswert. */
export const davSetCollectionColor = (id: number, color: string | null) =>
  invoke<void>("dav_set_collection_color", { id, color });
export const davEvents = (from: number, to: number) =>
  invoke<EventOccurrence[]>("dav_events", { from, to, tz: localZone() });
export const davContacts = () => invoke<ContactRow[]>("dav_contacts");
export const davItem = (id: number) => invoke<ItemView>("dav_item", { id, tz: localZone() });
/** Erinnerung je Termin (Feature 38). */
export type AlarmChoice =
  | { kind: "default" }
  | { kind: "none" }
  | { kind: "before"; minutes: number }
  | { kind: "custom" };
export const ALARM_MINUTES = [15, 30, 60, 1440] as const;
/** Link Nummer `number` (ab 1) aus der Notiz eines Termins im Browser öffnen. */
export const davOpenLink = (id: number, number: number) => invoke<void>("dav_open_link", { id, number });
/** #173: Notiz eines Termins als abgeschottete HTML-Ansicht (`smc-html`). */
export const davEventHtml = (id: number) => invoke<HtmlView>("dav_event_html", { id });
export const davSaveEvent = (collectionId: number, id: number | null, event: EventInput) =>
  invoke<SaveResult>("dav_save_event", { collectionId, id, event });
export const davSaveContact = (collectionId: number, id: number | null, contact: ContactInput) =>
  invoke<SaveResult>("dav_save_contact", { collectionId, id, contact });
/** Eingebetteten öffentlichen Schlüssel eines Kontakts in den Schlüsselbund übernehmen. */
export const davContactKeyImport = (id: number, index: number) =>
  invoke<ImportOutcome>("dav_contact_key_import", { id, index });
export const davDeleteItem = (id: number) => invoke<Outcome>("dav_delete_item", { id });
/** Nur ein Vorkommen einer Serie löschen (#159). `start`: Beginn wie im
 *  Kalender angezeigt; `tz`: Zeitzone des Systems (`localZone()`). */
export const davDeleteOccurrence = (id: number, start: number, tz: string) =>
  invoke<Outcome>("dav_delete_occurrence", { id, start, tz });
export const davResolveConflict = (id: number, keepMine: boolean) =>
  invoke<Outcome>("dav_resolve_conflict", { id, keepMine });
export const davSetSyncInterval = (id: string, minutes: number) =>
  invoke<void>("dav_set_sync_interval", { id, minutes });
export const davDiscardPending = (id: number) => invoke<void>("dav_discard_pending", { id });
export const onDavSync = (cb: (e: DavSyncEvent) => void): Promise<UnlistenFn> =>
  listen<DavSyncEvent>("dav-abgleich", (e) => cb(e.payload));

// ---------------------------------------------------------------------------
// Benachrichtigungen

export interface NotifyPrefs {
  /** Neue E-Mails (entsperrt mit Absender und Betreff). */
  mail: boolean;
  /** Gesperrt: „Neue E-Mail im Konto …“. */
  mailLocked: boolean;
  reminders: boolean;
  /** Gesperrt: „Termin im Kalender … findet in x Minuten statt“. */
  remindersLocked: boolean;
  /** Standard-Erinnerung in Minuten oder null (keine). */
  defaultAlarm: number | null;
}

export const DEFAULT_ALARMS = [null, 15, 60] as const;

export const notifyPreferencesGet = () => invoke<NotifyPrefs>("notify_preferences_get");
export const notifyPreferencesSet = (prefs: NotifyPrefs) =>
  invoke<NotifyPrefs>("notify_preferences_set", { prefs });

// ---------------------------------------------------------------------------
// Alltag: gelesen, Abgleich-Takt, Passwörter

export interface MailSyncInfo {
  accountId: string;
  /** Abgleich-Takt in Minuten (1, 5, 10, 30, 60). */
  syncMinutes: number;
  /** Letzter erfolgreicher Abgleich (Sekunden) oder null. */
  lastSync: number | null;
}

/** Lokal sofort gelesen; an den Server über den Abgleich (vorgemerkt). */
export const markRead = (accountId: string, messageId: number) =>
  invoke<{ changed: boolean }>("mark_read", { accountId, messageId });
export const mailSyncInfo = () => invoke<MailSyncInfo[]>("mail_sync_info");
export const setMailSyncInterval = (accountId: string, minutes: number) =>
  invoke<void>("set_mail_sync_interval", { accountId, minutes });
/** Bald abgleichen (nach Ordnerwechsel); nicht öfter als alle 20 s. */
export const syncSoon = (accountId: string) => invoke<void>("sync_soon_cmd", { accountId });
/** Passwort von Hand: im Schlüsselbund speichern oder nur bis zur Sperre. */
export const accountPassword = (accountId: string, password: string, remember: boolean) =>
  invoke<void>("account_password", { accountId, password, remember });
export const forgetAccountPassword = (accountId: string) =>
  invoke<void>("forget_account_password", { accountId });

/** Fehler, bei denen eine Passworteingabe von Hand hilft. */
export function needsPassword(e: unknown): boolean {
  const t = errorText(e);
  return t.includes("Schlüsselbund") || t.includes("Kein Passwort für dieses Konto");
}

// ------------------------------------------------------------------ Relay

export type RelayState = "off" | "unknown" | "connected" | "disconnected";

export interface RelayStatus {
  state: RelayState;
  error: string | null;
  since: number;
}

export interface RelaySettings {
  enabled: boolean;
  url: string;
  pin: string | null;
  hasToken: boolean;
  tokenStored: boolean;
  /** Durch die angewendete Konfiguration vom Relay festgelegt (#142):
   *  nicht abschaltbar, Adresse fest. Fehlt bei älteren Kernen. */
  locked?: boolean;
}

export interface RelayInput {
  enabled: boolean;
  url: string;
  pin: string | null;
  /** Neues Token; leer bzw. null behält das vorhandene. */
  token: string | null;
}

export const relayGet = () => invoke<RelaySettings>("relay_get");
export const relaySet = (input: RelayInput) => invoke<RelayStatus>("relay_set", { input });
export const relayForgetToken = () => invoke<RelayStatus>("relay_forget_token");
export const relayStatus = () => invoke<RelayStatus>("relay_status");
export const relayProbe = () => invoke<RelayStatus>("relay_probe");
/** Konfiguration vom Relay (Schema smc-config.v1), Vorschau ohne Passwörter. */
export interface RelayConfigPreview {
  accounts: { id: string; name: string; email: string; imap: string; smtp: string; aliases: string[]; exists: boolean }[];
  dav: { id: string; name: string; url: string; exists: boolean }[];
  released: number;
}
export interface RelayConfigReport {
  entries: { kind: "account" | "dav"; id: string; name: string; ok: boolean; error: string | null }[];
  released: number;
}
export const relayConfigFetch = () => invoke<RelayConfigPreview>("relay_config_fetch");
export const relayConfigApply = () => invoke<RelayConfigReport>("relay_config_apply");
/** Lokale Kennungen der vom Relay eingerichteten (schreibgeschützten) Einträge. */
export const relayManaged = () => invoke<{ accounts: string[]; dav: string[] }>("relay_managed");
export const appRestart = () => invoke<void>("app_restart");
/** Remote-Wipe (Feature 40): Umfang laut Relay. */
export type WipeScope = "managed" | "all";
/** Ereignis nach einem Remote-Wipe; Anzahlen der entfernten Konten. */
export interface WipeEvent {
  scope: WipeScope;
  accounts: number;
  dav: number;
  failed: number;
  /** #184: alles gelöscht (bei „all“ auch Token und Tresor); fehlt bei älteren Meldungen. */
  complete?: boolean;
  /** #184: bei „all“ wurde der Tresor gelöscht. */
  vaultDeleted?: boolean;
}
/** Eintrag im Protokoll (`at`: Unix-Sekunden). */
export interface WipeRecord extends WipeEvent {
  at: number;
  /** #184: Einmal-Kennung der Anweisung. */
  id?: string;
  /** #184: wegen der früheren lokalen Obergrenze nicht ausgeführt (nur ältere Einträge, #186). */
  refused?: boolean;
}
export const relayWipeLog = () => invoke<WipeRecord[]>("relay_wipe_log");
export const onRelayWipe = (cb: (e: WipeEvent) => void): Promise<UnlistenFn> =>
  listen<WipeEvent>("relay-wipe", (e) => cb(e.payload));
export const onRelayStatus = (cb: (s: RelayStatus) => void): Promise<UnlistenFn> =>
  listen<RelayStatus>("relay-status", (e) => cb(e.payload));
