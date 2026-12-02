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
export const lock = () => invoke<void>("lock");
export const reportActivity = () => invoke<void>("report_activity");
export const setAutoLockMinutes = (minutes: number) =>
  invoke<void>("set_auto_lock_minutes", { minutes });
export const changePassword = (old: string, newPassword: string, confirm: string) =>
  invoke<void>("change_password", { old, new: newPassword, confirm });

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
export const addAccount = (input: AccountInput, password: string) =>
  invoke<AddResult>("add_account", { input, password });
export const deleteAccount = (id: string) => invoke<void>("delete_account", { id });
export const testAccount = (id: string) => invoke<void>("test_account", { id });

/** Standardports je Verbindungsart. */
export const defaultPort = {
  imap: { tls: 993, starttls: 143 },
  smtp: { tls: 465, starttls: 587 },
} as const;
