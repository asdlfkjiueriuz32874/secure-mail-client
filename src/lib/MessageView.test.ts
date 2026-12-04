// Sicherheitstests der Leseansicht: Fremder Inhalt darf nie als HTML wirken.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReadResult } from "./api";
import MessageView from "./MessageView.svelte";

function result(text: string, extra: Partial<NonNullable<ReadResult["view"]>> = {}): ReadResult {
  return {
    state: "ok",
    view: {
      subject: "Betreff",
      from: "Alice <alice@example.org>",
      to: "bob@example.org",
      cc: "",
      date: 1_796_200_000,
      text,
      truncated: false,
      fromHtml: false,
      hasHtml: false,
      attachments: [],
      ...extra,
    },
  };
}

afterEach(cleanup);

describe("MessageView", () => {
  it("zeigt HTML im Text nur als Zeichen, ohne Elemente zu erzeugen", () => {
    const boese =
      '<img src="https://tracker.example.org/p.gif" onerror="alert(1)"><script>alert(2)</script><a href="javascript:alert(3)">x</a>';
    const { container } = render(MessageView, { result: result(boese) });
    const body = screen.getByTestId("body");
    expect(body.textContent).toBe(boese);
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("a")).toBeNull();
  });

  it("macht Links nicht anklickbar", () => {
    const { container } = render(MessageView, { result: result("Siehe https://example.org/login") });
    expect(container.querySelector("a")).toBeNull();
  });

  it("HTML im Betreff und Absender bleibt Text", () => {
    const { container } = render(MessageView, {
      result: result("x", { subject: "<b>fett</b>", from: "<img src=x>" }),
    });
    expect(container.querySelector("b")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByText("<b>fett</b>")).toBeTruthy();
  });

  it("Status steht außerhalb des Nachrichteninhalts", () => {
    const { container } = render(MessageView, { result: result("Inhalt", { fromHtml: true }) });
    const status = screen.getByTestId("status");
    const body = screen.getByTestId("body");
    expect(body.contains(status)).toBe(false);
    expect(status.textContent).toContain("reiner Text");
    expect(status.textContent).toContain("HTML");
    // Eine Nachricht kann den Status nicht vortäuschen: ihr Text steht nur im Inhalt.
    expect(container.querySelectorAll("[data-testid=status]").length).toBe(1);
  });

  it("zu große und unlesbare Nachrichten werden nicht angezeigt", () => {
    const gross = render(MessageView, { result: { state: "too_large", view: null } });
    expect(gross.container.textContent).toContain("25 MB");
    gross.unmount();
    const kaputt = render(MessageView, { result: { state: "unparsable", view: null } });
    expect(kaputt.container.textContent).toContain("nicht sicher gelesen");
    expect(kaputt.container.querySelector("[data-testid=body]")).toBeNull();
  });

  it("Anhänge werden nur aufgelistet", () => {
    const { container } = render(MessageView, {
      result: result("x", { attachments: [{ index: 0, name: "rechnung.pdf", mime: "application/pdf", size: 2048 }] }),
    });
    expect(container.textContent).toContain("rechnung.pdf");
    expect(container.textContent).toContain("2 KB");
    expect(container.querySelector("a, iframe, object, embed")).toBeNull();
  });

  it("Anhang speichern erst nach Hinweis und Bestätigung", async () => {
    const onExport = vi.fn(async () => ({ saved: true, path: "/home/test/Downloads/rechnung.pdf" }));
    render(MessageView, {
      result: result("x", { attachments: [{ index: 0, name: "rechnung.pdf", mime: "application/pdf", size: 10 }] }),
      onExport,
    });
    await fireEvent.click(screen.getByText("Speichern …"));
    expect(onExport).not.toHaveBeenCalled();
    expect(screen.getByText(/nicht auf Schadsoftware geprüft/)).toBeTruthy();
    expect(screen.getByText(/unverschlüsselte Kopie/)).toBeTruthy();
    await fireEvent.click(screen.getByText("Ungeprüft speichern …"));
    expect(onExport).toHaveBeenCalledWith(0);
    expect(await screen.findByText(/Gespeichert unter/)).toBeTruthy();
  });

  it("Abbrechen speichert nichts", async () => {
    const onExport = vi.fn(async () => ({ saved: true, path: "/x" }));
    render(MessageView, {
      result: result("x", { attachments: [{ index: 0, name: "a.bin", mime: "application/octet-stream", size: 1 }] }),
      onExport,
    });
    await fireEvent.click(screen.getByText("Speichern …"));
    await fireEvent.click(screen.getByText("Abbrechen"));
    expect(onExport).not.toHaveBeenCalled();
  });

  it("verschlüsselt und gültig signiert: Status außerhalb des Inhalts", () => {
    const r = result("Geheimer Text");
    r.crypto = {
      encrypted: true,
      decryptError: null,
      signatures: [{ kind: "good", fingerprint: "AB".repeat(20), signer: "Bob <bob@example.org>", senderMatches: true }],
      protectedSubject: true,
      inlinePgp: false,
    };
    render(MessageView, { result: r });
    const status = screen.getByTestId("status");
    const body = screen.getByTestId("body");
    expect(status.contains(screen.getByTestId("crypto-encrypted"))).toBe(true);
    expect(status.contains(screen.getByTestId("sig-good"))).toBe(true);
    expect(body.contains(screen.getByTestId("sig-good"))).toBe(false);
  });

  it("Nachricht kann keinen Signaturstatus vortäuschen", () => {
    // Text, der wie die Statusmeldung aussieht, bleibt Teil des Inhalts.
    render(MessageView, { result: result("Gültig signiert von Bank <bank@example.org>") });
    expect(screen.queryByTestId("sig-good")).toBeNull();
  });

  it("Entschlüsselungsfehler zeigt keinen Inhalt", () => {
    const r = result("");
    r.crypto = { encrypted: true, decryptError: "Die Nachricht ist beschädigt.", signatures: [], protectedSubject: false, inlinePgp: false };
    render(MessageView, { result: r });
    expect(screen.getByTestId("crypto-error").textContent).toContain("beschädigt");
    expect(screen.queryByTestId("body")).toBeNull();
  });

  it("Warnungen für ungültige, unbekannte und fremde Signaturen", () => {
    const r = result("x");
    r.crypto = {
      encrypted: false,
      decryptError: null,
      signatures: [
        { kind: "bad", reason: "Die Signatur passt nicht zum Inhalt." },
        { kind: "unknownKey", issuer: "1234ABCD" },
        { kind: "good", fingerprint: "CD".repeat(20), signer: "Mallory <m@example.org>", senderMatches: false },
      ],
      protectedSubject: false,
      inlinePgp: false,
    };
    render(MessageView, { result: r });
    expect(screen.getByTestId("sig-bad")).toBeTruthy();
    expect(screen.getByTestId("sig-unknown")).toBeTruthy();
    expect(screen.getByTestId("sig-mismatch").textContent).toContain("nicht zur Absenderadresse");
    expect(screen.queryByTestId("sig-good")).toBeNull();
  });
});
