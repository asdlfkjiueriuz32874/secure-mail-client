// #150: Empfänger aus dem Adressbuch mit Komma im Namen bleiben beim
// Zerlegen ein Eintrag (Senden, Antworten, Weiterleiten).
import { describe, expect, it } from "vitest";
import { applyRecipient, splitRecipients } from "./format";

describe("Empfänger mit Komma im Namen (#150)", () => {
  it("Auswahl aus dem Adressbuch bleibt ein Empfänger", () => {
    let feld = applyRecipient("", { name: "Holzmann, Andreas", email: "andreas@example.org" });
    feld = applyRecipient(feld, { name: "Bob", email: "bob@example.org" });
    expect(feld).toBe('"Holzmann, Andreas" <andreas@example.org>, Bob <bob@example.org>, ');
    expect(splitRecipients(feld)).toEqual(['"Holzmann, Andreas" <andreas@example.org>', "Bob <bob@example.org>"]);
  });

  it("Semikolon, @ und Klammern im Namen sowie Trenner außerhalb", () => {
    expect(
      splitRecipients('"Team; Vertrieb" <vertrieb@example.org>; "a@b (alt)" <alt@example.org>\n c@example.org'),
    ).toEqual(['"Team; Vertrieb" <vertrieb@example.org>', '"a@b (alt)" <alt@example.org>', "c@example.org"]);
  });

  it("Komma in spitzen Klammern trennt nicht, leere Einträge fallen weg", () => {
    expect(splitRecipients("x <a,b@example.org>,, ;")).toEqual(["x <a,b@example.org>"]);
  });
});
