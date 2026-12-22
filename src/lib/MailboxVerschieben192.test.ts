import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import Mailbox from "./Mailbox.svelte";

const account = { id: "a", name: "Alice", email: "alice@example.org" };
const folder = (id: number, name: string, specialUse: string | null, selectable = true) => ({
  id,
  name,
  displayName: name,
  specialUse,
  selectable,
  total: 0,
  unread: 0,
});
const folders = [folder(1, "INBOX", "inbox"), folder(3, "Projekte", null), folder(5, "Nur Ebene", null, false)];
const row = { id: 10, subject: "Hallo", from: "bob@example.org", date: 0, seen: true, flagged: false, preview: "" };
let fail = false;

beforeEach(() => {
  fail = false;
  invoke.mockReset();
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "list_accounts") return Promise.resolve([account]);
    if (cmd === "list_folders") return Promise.resolve(folders);
    if (cmd === "list_messages") return Promise.resolve([row]);
    if (cmd === "move_messages") return fail ? Promise.reject("Server nicht erreichbar.") : Promise.resolve();
    if (/_list$|^list_/.test(cmd)) return Promise.resolve([]);
    return Promise.resolve(undefined);
  });
});
afterEach(cleanup);

async function moveViaMenu() {
  render(Mailbox, { onsettings: () => {}, onlock: () => {} });
  const item = await screen.findByRole("option");
  await fireEvent.contextMenu(item);
  await fireEvent.click(screen.getByTestId("ctx-verschieben"));
  const sub = await screen.findByRole("menu", { name: "Zielordner" });
  return sub;
}

describe("#192 Verschieben über das Kontextmenü (Postfach)", () => {
  it("bietet nur andere auswählbare Ordner und nutzt move_messages", async () => {
    const sub = await moveViaMenu();
    expect(within(sub).getAllByRole("menuitem").map((e) => e.textContent!.trim())).toEqual(["Projekte"]);
    await fireEvent.click(within(sub).getByRole("menuitem"));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("move_messages", { accountId: "a", folderId: 1, messageIds: [10], targetFolderId: 3 }),
    );
  });

  it("Fehler: Liste bleibt, Meldung sichtbar", async () => {
    fail = true;
    const sub = await moveViaMenu();
    await fireEvent.click(within(sub).getByRole("menuitem"));
    expect((await screen.findByRole("alert")).textContent).toContain("Server nicht erreichbar");
    expect(screen.getAllByRole("option")).toHaveLength(1);
  });
});
