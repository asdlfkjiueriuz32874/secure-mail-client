import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import Compose from "./Compose.svelte";
import { emptyDraft, moveRecipient } from "./format";

const BOB = '"Muster, Bob" <bob@example.org>';

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "check_recipients") return Promise.resolve({ canEncrypt: false, canSign: false, recipients: [] });
    if (cmd === "crypto_preferences_get") return Promise.resolve({ autoEncrypt: true });
    if (cmd === "senders_list") return Promise.resolve({ senders: [], last: null });
    if (cmd === "save_draft") return Promise.resolve(1);
    return Promise.resolve(undefined);
  });
});
afterEach(() => {
  cleanup();
  delete (document as { elementFromPoint?: unknown }).elementFromPoint;
});

const open = (over: Partial<ReturnType<typeof emptyDraft>> = {}) =>
  render(Compose, { accountId: "a", initial: { ...emptyDraft(), to: `${BOB}, `, ...over }, onDone: () => {}, onCancel: () => {} });

const row = (f: string) => document.querySelector<HTMLElement>(`[data-recipient-field="${f}"]`);
const chips = (f: string) => [...(row(f)?.querySelectorAll(".chip") ?? [])].map((c) => c.textContent!.trim());
const pointer = (el: EventTarget, type: string, x: number) =>
  fireEvent(el as Element, new MouseEvent(type, { bubbles: true, clientX: x, clientY: 10, button: 0 }));

/** Chip ziehen; `target()` liefert das Element unter dem Zeiger beim Loslassen. */
async function drag(from: string, target: () => Element | null) {
  const chip = row(from)!.querySelector(".chip")!;
  document.elementFromPoint = () => target();
  await pointer(chip, "pointerdown", 0);
  await pointer(window, "pointermove", 40);
  await pointer(window, "pointerup", 40);
}

describe("#191 Hilfsfunktion", () => {
  it("verschiebt genau einen Eintrag und lässt den angefangenen stehen", () => {
    expect(moveRecipient(`${BOB}, x@example.org, ang`, "c@example.org", 0, BOB)).toEqual({
      from: "x@example.org, ang",
      to: `c@example.org, ${BOB}, `,
    });
    expect(moveRecipient("a@example.org, a@example.org", "", 1, "a@example.org")).toEqual({
      from: "a@example.org, ",
      to: "a@example.org, ",
    });
    expect(moveRecipient("a@example.org, ", "A <A@EXAMPLE.ORG>, ", 0, "a@example.org")).toBe("duplicate");
    expect(moveRecipient("a@example.org, ", "", 0, "b@example.org")).toBeNull();
  });
});

describe("#191 Chips ziehen", () => {
  const fields = ["to", "cc", "bcc"] as const;
  for (const from of fields)
    for (const to of fields) {
      if (from === to) continue;
      it(`von ${from} nach ${to}`, async () => {
        open({ to: "", [from]: `${BOB}, ` });
        await drag(from, () => row(to));
        await waitFor(() => expect(chips(to)).toEqual(["Muster, Bob"]));
        if (row(from)) expect(chips(from)).toEqual([]);
      });
    }

  it("blendet Cc und Bcc nur während des Ziehens ein, wenn sie leer bleiben", async () => {
    open();
    expect(row("cc")).toBeNull();
    document.elementFromPoint = () => null;
    await pointer(row("to")!.querySelector(".chip")!, "pointerdown", 0);
    await pointer(window, "pointermove", 40);
    expect(row("cc")).not.toBeNull();
    expect(row("bcc")).not.toBeNull();
    await pointer(window, "pointerup", 40); // außerhalb
    expect(row("cc")).toBeNull();
    expect(chips("to")).toEqual(["Muster, Bob"]);
  });

  it("Esc und pointercancel ändern nichts; danach bewirkt Loslassen nichts", async () => {
    for (const abort of ["esc", "cancel"]) {
      open();
      document.elementFromPoint = () => row("cc");
      await pointer(row("to")!.querySelector(".chip")!, "pointerdown", 0);
      await pointer(window, "pointermove", 40);
      if (abort === "esc") await fireEvent.keyDown(window, { key: "Escape" });
      else await pointer(window, "pointercancel", 40);
      await pointer(window, "pointerup", 40);
      expect(chips("to")).toEqual(["Muster, Bob"]);
      expect(row("cc")).toBeNull();
      expect(document.documentElement.classList.contains("msg-dragging")).toBe(false);
      cleanup();
    }
  });

  it("Sperren (Fenster entfernt) während des Ziehens bricht ab", async () => {
    const view = open();
    document.elementFromPoint = () => row("cc");
    await pointer(row("to")!.querySelector(".chip")!, "pointerdown", 0);
    await pointer(window, "pointermove", 40);
    view.unmount();
    await pointer(window, "pointerup", 40);
    expect(document.documentElement.classList.contains("msg-dragging")).toBe(false);
    expect(invoke.mock.calls.filter((c) => c[0] === "save_draft" || c[0] === "send_message")).toHaveLength(0);
  });

  it("Dublette im Ziel: beide Felder unverändert, Hinweis", async () => {
    open({ cc: "bob@example.org, " });
    await drag("to", () => row("cc"));
    expect(chips("to")).toEqual(["Muster, Bob"]);
    expect(chips("cc")).toEqual(["bob@example.org"]);
    expect(screen.getByTestId("empfaenger-hinweis").textContent).toContain("steht bereits in Cc");
  });

  it("speichert den Entwurf mit dem Empfänger nur in Bcc und prüft die Schlüssel neu", async () => {
    open();
    await drag("to", () => row("bcc"));
    await new Promise((r) => setTimeout(r, 1800));
    const saved = invoke.mock.calls.filter((c) => c[0] === "save_draft").at(-1)![1] as { draft: Record<string, string> };
    expect(saved.draft.to).toBe("");
    expect(saved.draft.cc).toBe("");
    expect(saved.draft.bcc).toBe(`${BOB}, `);
    expect(invoke.mock.calls.filter((c) => c[0] === "check_recipients").length).toBeGreaterThan(0);
  });
});

describe("#191 Menü „Verschieben nach“", () => {
  it("per Tastatur: öffnen, Ziel wählen, Fokus im Ziel, Ansage", async () => {
    open();
    const chip = within(row("to")!).getByRole("button", { name: "Muster, Bob in An: verschieben" });
    chip.focus();
    await fireEvent.keyDown(chip, { key: "F10", shiftKey: true });
    const menu = await screen.findByRole("menu", { name: "Verschieben nach" });
    const [cc, bcc] = within(menu).getAllByRole("menuitem");
    expect(within(menu).getAllByRole("menuitem").map((e) => e.textContent)).toEqual(["Cc", "Bcc"]);
    await waitFor(() => expect(document.activeElement).toBe(cc));
    await fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(bcc);
    await fireEvent.click(bcc!);
    await waitFor(() => expect(chips("bcc")).toEqual(["Muster, Bob"]));
    await waitFor(() => expect(row("bcc")!.contains(document.activeElement)).toBe(true));
    expect(screen.getByTestId("empfaenger-hinweis").textContent).toBe("Muster, Bob nach Bcc verschoben.");
  });

  it("Esc schließt ohne Änderung und gibt den Fokus zurück", async () => {
    open();
    const chip = within(row("to")!).getByRole("button", { name: "Muster, Bob in An: verschieben" });
    await fireEvent.click(chip);
    const menu = await screen.findByRole("menu");
    await fireEvent.keyDown(menu, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(chip);
    expect(chips("to")).toEqual(["Muster, Bob"]);
  });
});
