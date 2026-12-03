// Anzeigehilfen. Reine Funktionen, ohne Zugriff auf DOM oder Backend.

const dateTime = new Intl.DateTimeFormat("de-DE", {
  day: "2-digit",
  month: "2-digit",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});
const timeOnly = new Intl.DateTimeFormat("de-DE", { hour: "2-digit", minute: "2-digit" });
const dateOnly = new Intl.DateTimeFormat("de-DE", { day: "2-digit", month: "2-digit", year: "numeric" });

/** Datum für die Liste: heute nur Uhrzeit, sonst Datum. */
export function listDate(ts: number | null, now: Date = new Date()): string {
  if (ts === null || !Number.isFinite(ts)) return "";
  const d = new Date(ts * 1000);
  const sameDay =
    d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  return sameDay ? timeOnly.format(d) : dateOnly.format(d);
}

/** Datum und Uhrzeit für die Leseansicht. */
export function fullDate(ts: number | null): string {
  if (ts === null || !Number.isFinite(ts)) return "unbekannt";
  return dateTime.format(new Date(ts * 1000));
}

/** Größe in Byte, KB, MB (dezimal, deutsch). */
export function size(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1000) return `${bytes} Byte`;
  const units = ["KB", "MB", "GB"];
  let v = bytes;
  let u = -1;
  do {
    v /= 1000;
    u++;
  } while (v >= 1000 && u < units.length - 1);
  return `${v.toLocaleString("de-DE", { maximumFractionDigits: 1 })} ${units[u]}`;
}

const specialNames: Record<string, string> = {
  inbox: "Posteingang",
  sent: "Gesendet",
  drafts: "Entwürfe",
  trash: "Papierkorb",
  junk: "Spam",
  archive: "Archiv",
};

/** Anzeigename eines Ordners: Sonderordner deutsch, sonst Servername. */
export function folderLabel(f: { specialUse: string | null; displayName: string }): string {
  return (f.specialUse && specialNames[f.specialUse]) || f.displayName;
}

/** Nur der Name aus „Name <adresse>“. */
export function senderName(from: string): string {
  const m = /^(.*?)\s*<[^>]*>$/.exec(from);
  const name = m?.[1]?.trim().replace(/^"|"$/g, "");
  return name || from || "(unbekannt)";
}
