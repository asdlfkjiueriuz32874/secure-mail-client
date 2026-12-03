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

/** Empfängerfeld in einzelne Adressen zerlegen (Komma, Semikolon, Zeilenumbruch). */
export function splitRecipients(s: string): string[] {
  return s
    .split(/[,;\n]/)
    .map((x) => x.trim())
    .filter((x) => x.length > 0);
}

/** Vorbelegung des Schreibfensters. */
export interface ComposeDraft {
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  /** Lokale Nachricht, auf die geantwortet wird. */
  replyTo: number | null;
  /** Antwort auf eine verschlüsselte Nachricht. */
  encrypted: boolean;
  /** Gespeicherter Entwurf, der fortgesetzt wird. */
  draftId: number | null;
  /** Gespeicherte Wahl; `null` = Vorgabe aus den eigenen Schlüsseln. */
  encrypt: boolean | null;
  sign: boolean | null;
}

export const emptyDraft = (): ComposeDraft => ({
  to: "",
  cc: "",
  bcc: "",
  subject: "",
  body: "",
  replyTo: null,
  encrypted: false,
  draftId: null,
  encrypt: null,
  sign: null,
});

/** Gespeicherten Entwurf im Schreibfenster fortsetzen. */
export function fromStoredDraft(d: {
  id: number;
  to: string;
  cc: string;
  bcc: string;
  subject: string;
  body: string;
  encrypt: boolean;
  sign: boolean;
  replyTo: number | null;
  protected: boolean;
}): ComposeDraft {
  return {
    to: d.to,
    cc: d.cc,
    bcc: d.bcc,
    subject: d.subject,
    body: d.body,
    replyTo: d.replyTo,
    encrypted: d.protected,
    draftId: d.id,
    encrypt: d.encrypt,
    sign: d.sign,
  };
}

/** Vorbelegung für eine Antwort; eigene Adresse wird bei „Allen antworten“ entfernt. */
export function replyDraft(
  info: { replyTo: string[]; others: string[]; subject: string; quote: string; encrypted: boolean },
  messageId: number,
  own: string,
  all: boolean,
  intro: string,
): ComposeDraft {
  const self = own.toLowerCase();
  const to = info.replyTo.filter((a) => a.toLowerCase() !== self);
  const cc = all
    ? info.others.filter((a) => a.toLowerCase() !== self && !to.some((t) => t.toLowerCase() === a.toLowerCase()))
    : [];
  return {
    ...emptyDraft(),
    to: (to.length ? to : info.replyTo).join(", "),
    cc: [...new Set(cc)].join(", "),
    subject: info.subject,
    body: `\n\n${intro}\n${info.quote}`,
    replyTo: messageId,
    encrypted: info.encrypted,
  };
}

/** Text zum Status eines Eintrags im Postausgang. */
export function outboxLabel(status: string, sentCopy: boolean): string {
  switch (status) {
    case "queued":
      return "Wartet auf Versand";
    case "sending":
      return "Wird gesendet";
    case "accepted":
      return sentCopy ? "Gesendet" : "Gesendet – Kopie in „Gesendet“ wird nachgeholt";
    case "unclear":
      return "Versandstatus unklar";
    case "rejected":
      return "Vom Server abgelehnt";
    default:
      return status;
  }
}

export const keySourceLabel: Record<string, string> = {
  wkd: "Web Key Directory der Domain",
  keyserver: "keys.openpgp.org",
};

export const publishStateLabel: Record<string, string> = {
  unpublished: "nicht veröffentlicht",
  pending: "Bestätigungsmail verschickt",
  published: "veröffentlicht",
  revoked: "widerrufen",
};

/** Grund, warum für einen Empfänger nicht verschlüsselt werden kann. */
export const keyProblemLabel: Record<string, string> = {
  missing: "kein Schlüssel",
  revoked: "Schlüssel widerrufen",
  expired: "Schlüssel abgelaufen",
  weak: "Schlüssel unsicher",
  noEncryption: "Schlüssel kann nicht verschlüsseln",
};

/** Fingerabdruck in Vierergruppen, wie er zum Vergleichen vorgelesen wird. */
export function fingerprint(fpr: string): string {
  return (fpr.toUpperCase().match(/.{1,4}/g) ?? []).join(" ");
}

export const keyStatusLabel: Record<string, string> = {
  valid: "Gültig",
  revoked: "Widerrufen",
  expired: "Abgelaufen",
  weak: "Unsicher",
};

export const importActionLabel: Record<string, string> = {
  added: "hinzugefügt",
  updated: "aktualisiert",
  unchanged: "unverändert",
  rejected: "abgelehnt",
};

/** Betreff für die Liste: neutraler Platzhalter verschlüsselter Nachrichten (RFC 9788). */
export function listSubject(subject: string): string {
  const s = subject.trim();
  if (s === "..." || s === "[...]" || s === "…") return "Verschlüsselte Nachricht";
  return s || "(kein Betreff)";
}
