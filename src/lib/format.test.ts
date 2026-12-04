import { describe, expect, it } from "vitest";
import { fileBadge, fingerprint, folderLabel, initials, listSubject, fullDate, listDate, outboxLabel, replyDraft, senderName, size, snippetParts, splitRecipients } from "./format";

describe("format", () => {
  it("Größen", () => {
    expect(size(0)).toBe("0 Byte");
    expect(size(999)).toBe("999 Byte");
    expect(size(1500)).toBe("1,5 KB");
    expect(size(25_000_000)).toBe("25 MB");
    expect(size(-1)).toBe("");
    expect(size(Number.NaN)).toBe("");
  });

  it("Sonderordner auf Deutsch, sonst Servername", () => {
    expect(folderLabel({ specialUse: "inbox", displayName: "INBOX" })).toBe("Posteingang");
    expect(folderLabel({ specialUse: "sent", displayName: "Sent" })).toBe("Gesendet");
    expect(folderLabel({ specialUse: null, displayName: "Projekte" })).toBe("Projekte");
  });

  it("Absendername", () => {
    expect(senderName("Alice Beispiel <alice@example.org>")).toBe("Alice Beispiel");
    expect(senderName('"Bob" <bob@example.org>')).toBe("Bob");
    expect(senderName("carol@example.org")).toBe("carol@example.org");
    expect(senderName("")).toBe("(unbekannt)");
  });

  it("Datum", () => {
    const now = new Date(2026, 11, 2, 15, 0);
    const heute = new Date(2026, 11, 2, 9, 5).getTime() / 1000;
    const frueher = new Date(2026, 10, 30, 9, 5).getTime() / 1000;
    expect(listDate(heute, now)).toBe("09:05");
    // Design-Vorgabe (AGENTS.md Abschn. 12): sonst „Tag. Monat“.
    expect(listDate(frueher, now)).toBe("30. Nov.");
    expect(listDate(frueher - 365 * 86400, now)).toBe("30. Nov. 2025");
    expect(listDate(null, now)).toBe("");
    expect(fullDate(null)).toBe("unbekannt");
  });
});


describe("Senden", () => {
  it("Empfänger zerlegen", () => {
    expect(splitRecipients("a@example.org, b@example.org; c@example.org\n d@example.org,,")).toEqual([
      "a@example.org",
      "b@example.org",
      "c@example.org",
      "d@example.org",
    ]);
    expect(splitRecipients("  ")).toEqual([]);
  });

  it("Antwort: eigene Adresse entfernt, keine Doppelten", () => {
    const info = {
      replyTo: ["bob@example.org"],
      others: ["Alice@example.org", "carol@example.org", "bob@example.org", "carol@example.org"],
      subject: "Re: Frage",
      messageId: "<2@example.org>",
      references: ["<1@example.org>", "<2@example.org>"],
      quote: "> Hallo\n",
      from: "Bob <bob@example.org>",
      encrypted: false,
    };
    const einfach = replyDraft(info, 42, "alice@example.org", false, "Bob schrieb:");
    expect(einfach.to).toBe("bob@example.org");
    expect(einfach.cc).toBe("");
    expect(einfach.replyTo).toBe(42);
    expect(einfach.encrypted).toBe(false);
    expect(einfach.body).toContain("> Hallo");
    const alle = replyDraft(info, 42, "alice@example.org", true, "Bob schrieb:");
    expect(alle.cc).toBe("carol@example.org");
    expect(replyDraft({ ...info, encrypted: true }, 42, "alice@example.org", false, "x").encrypted).toBe(true);
  });

  it("Postausgang-Status", () => {
    expect(outboxLabel("unclear", false)).toBe("Versandstatus unklar");
    expect(outboxLabel("accepted", true)).toBe("Gesendet");
    expect(outboxLabel("accepted", false)).toContain("nachgeholt");
  });
});

describe("OpenPGP", () => {
  it("Fingerabdruck in Vierergruppen", () => {
    expect(fingerprint("6386a1ede00304febe60bcca15940cbf456662e8")).toBe(
      "6386 A1ED E003 04FE BE60 BCCA 1594 0CBF 4566 62E8",
    );
    expect(fingerprint("")).toBe("");
  });
});

describe("Liste", () => {
  it("neutraler Betreff verschlüsselter Nachrichten", () => {
    expect(listSubject("...")).toBe("Verschlüsselte Nachricht");
    expect(listSubject("[...]")).toBe("Verschlüsselte Nachricht");
    expect(listSubject("")).toBe("(kein Betreff)");
    expect(listSubject("Hallo")).toBe("Hallo");
  });
});

describe("Design-Hilfen", () => {
  it("Initialen und Anhangkennung", () => {
    expect(initials("Bob Beispiel <bob@example.org>")).toBe("BB");
    expect(initials("alice@example.org")).toBe("AE");
    expect(initials("")).toBe("?");
    expect(fileBadge("Angebot.pdf", "application/pdf")).toBe("PDF");
    expect(fileBadge("Nachricht.html", "text/html")).toBe("HTML");
    expect(fileBadge("foto.jpg", "image/jpeg")).toBe("BILD");
    expect(fileBadge("x", "application/octet-stream")).toBe("DATEI");
  });
});

describe("snippetParts", () => {
  it("trennt Fundstellen", () => {
    expect(snippetParts("a \u0002b\u0003 c")).toEqual([
      { text: "a ", hit: false },
      { text: "b", hit: true },
      { text: " c", hit: false },
    ]);
    expect(snippetParts("")).toEqual([]);
    expect(snippetParts("ohne")).toEqual([{ text: "ohne", hit: false }]);
  });
});
