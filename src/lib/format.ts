// Anzeigehilfen. Reine Funktionen, ohne Zugriff auf DOM oder Backend.

const dateTime = new Intl.DateTimeFormat("de-DE", {
  day: "2-digit",
  month: "2-digit",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});
const timeOnly = new Intl.DateTimeFormat("de-DE", { hour: "2-digit", minute: "2-digit" });
const MONTHS = ["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."];

/** Datum für die Liste: heute „14:32“, sonst „3. Dez.“, aus anderen Jahren „3. Dez. 2025“. */
export function listDate(ts: number | null, now: Date = new Date()): string {
  if (ts === null || !Number.isFinite(ts)) return "";
  const d = new Date(ts * 1000);
  const sameDay =
    d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  if (sameDay) return timeOnly.format(d);
  const base = `${d.getDate()}. ${MONTHS[d.getMonth()]}`;
  return d.getFullYear() === now.getFullYear() ? base : `${base} ${d.getFullYear()}`;
}

/** Nur die Adresse aus „Name <adresse>“ (für die Anzeige in spitzen Klammern). */
export function emailOf(from: string): string {
  const m = /<([^>]*)>\s*$/.exec(from);
  return m ? `<${m[1]}>` : from;
}

/** Reine E-Mail-Adresse aus „Name <adresse>“ oder „adresse“ (leer, wenn keine). */
export function addressOf(from: string): string {
  const m = /<([^>]*)>\s*$/.exec(from);
  const a = (m?.[1] ?? from).trim();
  return /^[^\s@<>]+@[^\s@<>]+$/.test(a) ? a : "";
}

/** Initialen für den Avatar („Bob Beispiel <…>“ → „BB“). */
export function initials(from: string): string {
  if (!from.trim()) return "?";
  const name = senderName(from).replace(/[<>"]/g, "").trim();
  const parts = name.split(/[\s@._-]+/).filter((p) => /\p{L}/u.test(p));
  const letters = parts.slice(0, 2).map((p) => [...p].find((ch) => /\p{L}/u.test(ch)) ?? "");
  return letters.join("").toUpperCase() || "?";
}

/** Kurzkennung für die Anhangkarte (nur Anzeige, aus Name und Typ). */
export function fileBadge(name: string, mime: string): string {
  const ext = /\.([a-z0-9]{1,5})$/i.exec(name)?.[1]?.toLowerCase() ?? "";
  if (mime === "text/html" || ext === "html" || ext === "htm") return "HTML";
  if (ext === "pdf" || mime === "application/pdf") return "PDF";
  if (ext === "ics" || mime === "text/calendar") return "ICS";
  if (ext === "vcf" || mime === "text/vcard") return "VCF";
  if (mime.startsWith("image/")) return "BILD";
  if (["zip", "gz", "7z", "rar", "tar"].includes(ext)) return "ZIP";
  if (["doc", "docx", "odt", "rtf"].includes(ext)) return "DOC";
  if (["xls", "xlsx", "ods", "csv"].includes(ext)) return "TAB";
  if (mime.startsWith("text/")) return "TXT";
  return "DATEI";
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

/** Empfängerfeld in einzelne Adressen zerlegen (Komma, Semikolon,
 *  Zeilenumbruch) – nur außerhalb von Anführungszeichen und spitzen
 *  Klammern, damit „"Nachname, Vorname" <adresse>“ ein Eintrag bleibt (#150). */
export function splitRecipients(s: string): string[] {
  const { done, rest } = recipientParts(s);
  const last = rest.trim();
  return last ? [...done, last] : done;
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
  /** Fortgesetzter Entwurf im HTML-Format (`null`: Nur Text oder neu). */
  html: string | null;
  /** Weitergeleitete lokale Nachricht. */
  forwardOf: number | null;
  /** Anhänge der weitergeleiteten Nachricht (nur zur Anzeige; die Daten holt der Kern). */
  forwardAttachments: { name: string; size: number }[];
  /** Eigene Anhänge (im Tresor abgelegt). */
  attachments: { id: number; name: string; mime: string; size: number }[];
  /** An und Cc der Originalnachricht (Antworten, Weiterleiten): Vorauswahl
   *  des Absenders (#152). */
  fromHints?: string;
  /** Arbeitskopie eines Entwurfs vom Server (#193). */
  server?: boolean;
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
  html: null,
  forwardOf: null,
  forwardAttachments: [],
  attachments: [],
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
  html?: string | null;
  forwardOf?: number | null;
  attachments?: { id: number; name: string; mime: string; size: number }[];
  server?: boolean;
  pristine?: boolean;
}): ComposeDraft {
  // #193: Ein frisch geöffneter, ungeschützter Server-Entwurf hat noch keine
  // eigene Schutzwahl; dann gelten die Vorgaben aus den eigenen Schlüsseln.
  const unchosen = !!d.pristine && !d.protected;
  return {
    to: d.to,
    cc: d.cc,
    bcc: d.bcc,
    subject: d.subject,
    body: d.body,
    replyTo: d.replyTo,
    encrypted: d.protected,
    draftId: d.id,
    encrypt: unchosen ? null : d.encrypt,
    sign: unchosen ? null : d.sign,
    html: d.html ?? null,
    forwardOf: d.forwardOf ?? null,
    forwardAttachments: [],
    attachments: d.attachments ?? [],
    server: d.server ?? false,
  };
}

/** Vorbelegung zum Weiterleiten: Betreff „WG: …“, Kopfangaben und Text als
 *  Zitat. Weiterleitungen verschlüsselter Nachrichten gehen nur verschlüsselt. */
export function forwardDraft(
  info: { subject: string; quote: string; encrypted: boolean; attachments: { name: string; size: number }[] },
  messageId: number,
): ComposeDraft {
  return {
    ...emptyDraft(),
    subject: info.subject,
    body: `\n\nWeitergeleitete Nachricht:\n${info.quote}`,
    encrypted: info.encrypted,
    forwardOf: messageId,
    forwardAttachments: info.attachments.map((a) => ({ name: a.name, size: a.size })),
  };
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** Reiner Text als einfaches HTML für den Editor: Absätze an Leerzeilen,
 *  Zeilenumbrüche als `<br>`, Zeilen mit „> “ als Blockzitat (verschachtelt).
 *  Alles wird maskiert; aus dem Text entsteht nie Markup. */
export function textToHtml(text: string): string {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let para: string[] = [];
  const flushPara = () => {
    if (para.length) out.push(`<p>${para.map(escapeHtml).join("<br>")}</p>`);
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const l = lines[i] ?? "";
    if (/^>/.test(l)) {
      flushPara();
      const inner: string[] = [];
      while (i < lines.length && /^>/.test(lines[i] ?? "")) {
        inner.push((lines[i] ?? "").replace(/^> ?/, ""));
        i++;
      }
      i--;
      out.push(`<blockquote>${textToHtml(inner.join("\n"))}</blockquote>`);
    } else if (l.trim() === "") {
      flushPara();
    } else {
      para.push(l);
    }
  }
  flushPara();
  return out.join("") || "<p></p>";
}

/** Vorbelegung für eine Antwort; eigene Adresse wird bei „Allen antworten“ entfernt. */
export function replyDraft(
  info: { replyTo: string[]; others: string[]; subject: string; quote: string; encrypted: boolean },
  messageId: number,
  own: string | string[],
  all: boolean,
  intro: string,
): ComposeDraft {
  const selfs = (Array.isArray(own) ? own : [own]).map((o) => o.toLowerCase()).filter(Boolean);
  const isSelf = (a: string) => selfs.includes(a.toLowerCase());
  const to = info.replyTo.filter((a) => !isSelf(a));
  const cc = all
    ? info.others.filter((a) => !isSelf(a) && !to.some((t) => t.toLowerCase() === a.toLowerCase()))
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

/** Kommt die Adresse in einer Liste von Adressen (Kopfzeile als Text) vor?
 *  Ohne Rücksicht auf Groß-/Kleinschreibung, nur als ganze Adresse. */
export function hasAddress(list: string, email: string): boolean {
  const e = email.trim().toLowerCase();
  if (!e) return false;
  const l = list.toLowerCase();
  let i = l.indexOf(e);
  const sep = (c: string | undefined) => c === undefined || /[\s<>,;"'()]/.test(c);
  while (i >= 0) {
    if (sep(l[i - 1]) && sep(l[i + e.length])) return true;
    i = l.indexOf(e, i + 1);
  }
  return false;
}

export const senderKey = (s: { accountId: string; email: string }) => `${s.accountId}\n${s.email.toLowerCase()}`;

/** Vorauswahl „Von“ (#152): Antworten/Weiterleiten → eigene Adresse aus An/Cc
 *  des Originals (Konto der Nachricht zuerst); neue Nachricht → zuletzt
 *  genutzter Absender; sonst Hauptadresse des Kontos des Schreibfensters. */
export function pickSender<S extends { accountId: string; email: string; alias: boolean }>(
  senders: S[],
  opts: { account: string; hints?: string; last?: { accountId: string; email: string } | null; isNew: boolean },
): S | null {
  const hints = opts.hints ?? "";
  if (hints.trim()) {
    const ordered = [...senders.filter((s) => s.accountId === opts.account), ...senders.filter((s) => s.accountId !== opts.account)];
    const hit = ordered.find((s) => hasAddress(hints, s.email));
    if (hit) return hit;
  }
  if (opts.isNew && opts.last) {
    const k = senderKey(opts.last);
    const hit = senders.find((s) => senderKey(s) === k);
    if (hit) return hit;
  }
  return senders.find((s) => s.accountId === opts.account && !s.alias) ?? senders[0] ?? null;
}

/** Feature 46: Welches Element nach dem Entfernen gewählt wird. `order` ist
 *  die angezeigte Reihenfolge. Das erste verbleibende Element nach der
 *  letzten entfernten Position; gibt es keines, das neue letzte Element;
 *  `null`, wenn nichts übrig bleibt oder nichts davon angezeigt war. */
export function nextAfterRemoval(order: readonly number[], removed: readonly number[]): number | null {
  const gone = new Set(removed);
  let last = -1;
  order.forEach((id, i) => {
    if (gone.has(id)) last = i;
  });
  if (last < 0) return null;
  for (let i = last + 1; i < order.length; i++) if (!gone.has(order[i]!)) return order[i]!;
  for (let i = order.length - 1; i >= 0; i--) if (!gone.has(order[i]!)) return order[i]!;
  return null;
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

/** Zerlegt einen Such-Ausschnitt in Text und Fundstellen (\u0002 … \u0003).
 *  Ergebnis wird als Text gerendert, nie als HTML. */
export function snippetParts(snippet: string): { text: string; hit: boolean }[] {
  const out: { text: string; hit: boolean }[] = [];
  let hit = false;
  let buf = "";
  for (const ch of snippet) {
    if (ch === "\u0002" || ch === "\u0003") {
      if (buf) out.push({ text: buf, hit });
      buf = "";
      hit = ch === "\u0002";
    } else {
      buf += ch;
    }
  }
  if (buf) out.push({ text: buf, hit });
  return out;
}

/** Erlaubte Linkziele im Editor (wie die Allowlist im Kern). */
export function allowedHref(href: string): boolean {
  return /^(https?:\/\/[^\s]+|mailto:[^\s]+)$/i.test(href.trim());
}

/** Eingabe im Link-Feld ergänzen: „name@domain“ → mailto:, „example.org“ → https://. */
export function normalizeHref(h: string): string {
  const t = h.trim();
  if (/^[^\s@/:]+@[^\s@/]+\.[^\s@/]+$/.test(t)) return `mailto:${t}`;
  if (!/^[a-z][a-z0-9+.-]*:/i.test(t) && /^[^\s]+\.[^\s]+/.test(t)) return `https://${t}`;
  return t;
}

/** Letzter Eintrag eines Empfängerfelds (nach dem letzten Komma/Semikolon). */
export function lastRecipientToken(field: string): string {
  const i = Math.max(field.lastIndexOf(","), field.lastIndexOf(";"));
  return field.slice(i + 1).trim();
}

/** Adressen (klein geschrieben) der fertigen Einträge vor dem letzten. */
export function enteredRecipients(field: string): Set<string> {
  const i = Math.max(field.lastIndexOf(","), field.lastIndexOf(";"));
  const found = new Set<string>();
  if (i < 0) return found;
  for (const part of field.slice(0, i).split(/[,;]/)) {
    const m = part.match(/<([^<>]+)>/);
    const a = (m ? m[1]! : part).trim().toLowerCase();
    if (a.includes("@")) found.add(a);
  }
  return found;
}

/** Ersetzt den letzten Eintrag durch „Name <adresse>, “. Anführungszeichen
 *  um Namen mit Sonderzeichen, Steuerzeichen entfernt. Steht die Adresse
 *  schon im Feld, wird nur der angefangene Eintrag entfernt (keine Dublette). */
export function applyRecipient(field: string, s: { name: string; email: string }): string {
  const i = Math.max(field.lastIndexOf(","), field.lastIndexOf(";"));
  const head = i >= 0 ? field.slice(0, i + 1) + " " : "";
  if (enteredRecipients(field).has(s.email.toLowerCase())) return head;
  // eslint-disable-next-line no-control-regex
  const name = s.name.replace(/[\u0000-\u001f"<>]/g, "").trim();
  const entry = name && name !== s.email ? (/[,;@()]/.test(name) ? `"${name}" <${s.email}>` : `${name} <${s.email}>`) : s.email;
  return `${head}${entry}, `;
}

/** Signatur in einen neuen Entwurf einsetzen: unter dem eigenen Text, über
 *  einem Zitat; mit dem üblichen Trenner „-- “. */
export function insertSignature(body: string, signature: string): string {
  const sig = signature.trim();
  if (!sig) return body;
  const block = `\n\n-- \n${sig}`;
  return body.trim() === "" ? block : `${block}${body.startsWith("\n\n") ? body : `\n\n${body}`}`;
}

/** Modifiziertes UTF-7 (IMAP) dekodieren; ungültige Folgen bleiben stehen. */
export function decodeMutf7(s: string): string {
  const T = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
  return s.replace(/&([^-]*)-/g, (whole, enc: string) => {
    if (enc === "") return "&";
    let acc = 0;
    let bits = 0;
    const bytes: number[] = [];
    for (const c of enc) {
      const v = T.indexOf(c);
      if (v < 0) return whole;
      acc = (acc << 6) | v;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes.push((acc >> bits) & 0xff);
      }
    }
    if (bytes.length % 2) return whole;
    const units: number[] = [];
    for (let i = 0; i < bytes.length; i += 2) units.push((bytes[i]! << 8) | bytes[i + 1]!);
    return String.fromCharCode(...units);
  });
}

/** Anzeigename eines Labels: bekannter Name, sonst aus dem Schlüsselwort. */
export function labelName(keyword: string, labels: { name: string; keyword: string }[]): string {
  const l = labels.find((x) => x.keyword === keyword);
  // eslint-disable-next-line no-control-regex
  return l ? l.name : decodeMutf7(keyword).replace(/_/g, " ").replace(/[\u0000-\u001f]/g, "");
}

/** Empfängerfeld in fertige Einträge und den angefangenen letzten Eintrag
 *  zerlegen. Trenner (Komma, Semikolon, Zeilenumbruch) in Anführungszeichen
 *  oder spitzen Klammern zählen nicht („Müller, Hans“ <h@example.org>). */
export function recipientParts(field: string): { done: string[]; rest: string } {
  const done: string[] = [];
  let cur = "";
  let quoted = false;
  let angle = false;
  for (const ch of field) {
    if (ch === '"' && !angle) quoted = !quoted;
    else if (ch === "<" && !quoted) angle = true;
    else if (ch === ">" && !quoted) angle = false;
    if (!quoted && !angle && (ch === "," || ch === ";" || ch === "\n")) {
      if (cur.trim()) done.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  return { done, rest: cur.trimStart() };
}

/** #191: Genau einen Eintrag (Position `index`) von einem Empfängerfeld in
 *  ein anderes verschieben; Schreibweise bleibt. `"duplicate"`, wenn die
 *  Adresse im Ziel schon steht; `null`, wenn der Eintrag dort nicht (mehr)
 *  steht. Ein angefangener Eintrag in der Quelle bleibt angefangen. */
export function moveRecipient(
  from: string,
  to: string,
  index: number,
  entry: string,
): { from: string; to: string } | "duplicate" | null {
  const { done, rest } = recipientParts(from);
  const all = splitRecipients(from);
  if (all[index] !== entry) return null;
  const address = recipientChip(entry).address.toLowerCase();
  const target = splitRecipients(to);
  if (target.some((e) => recipientChip(e).address.toLowerCase() === address)) return "duplicate";
  const list = (l: string[]) => (l.length ? `${l.join(", ")}, ` : "");
  const keep = done.filter((_, i) => i !== index);
  return {
    from: index < done.length ? `${list(keep)}${rest}` : list(done),
    to: list([...target, entry]),
  };
}

/** Anzeige eines Eintrags als Chip: Name (ohne Anführungszeichen) oder
 *  Adresse; `valid`, wenn eine Adresse mit @ erkennbar ist. */
export function recipientChip(entry: string): { label: string; address: string; valid: boolean } {
  const m = entry.match(/^(.*?)<([^<>]+)>\s*$/);
  const address = (m ? m[2]! : entry).trim();
  const name = m ? m[1]!.trim().replace(/^"(.*)"$/, "$1").trim() : "";
  return { label: name || address, address, valid: /^[^\s@]+@[^\s@]+$/.test(address) };
}
