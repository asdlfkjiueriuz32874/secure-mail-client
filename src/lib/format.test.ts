import { describe, expect, it } from "vitest";
import { folderLabel, fullDate, listDate, senderName, size } from "./format";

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
    expect(listDate(frueher, now)).toBe("30.11.2026");
    expect(listDate(null, now)).toBe("");
    expect(fullDate(null)).toBe("unbekannt");
  });
});
