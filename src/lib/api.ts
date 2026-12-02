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
