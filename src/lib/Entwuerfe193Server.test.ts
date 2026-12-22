import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import Compose from "./Compose.svelte";
import MessageList from "./MessageList.svelte";
import { fromStoredDraft } from "./format";

const stored = {
  id: 7,
  to: "bob@example.org",
  cc: "",
  bcc: "geheim@example.org",
  subject: "Angebot",
  body: "Erste Fassung",
  encrypt: false,
  sign: false,
  html: null,
  replyTo: null,
  protected: false,
  updated: 0,
  attachments: [],
  server: true,
  pristine: true,
};

const check = { canEncrypt: false, canSign: false, recipients: [] };
let saveFails = false;

beforeEach(() => {
  saveFails = false;
  invoke.mockReset();
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "check_recipients") return Promise.resolve(check);
    if (cmd === "crypto_preferences_get") return Promise.resolve({ autoEncrypt: true });
    if (cmd === "senders_list") return Promise.resolve({ senders: [], last: null });
    if (cmd === "save_draft") return Promise.resolve(7);
    if (cmd === "save_server_draft") return saveFails ? Promise.reject("Server nicht erreichbar.") : Promise.resolve();
    return Promise.resolve(undefined);
  });
});

afterEach(cleanup);

const calls = (cmd: string) => invoke.mock.calls.filter((c) => c[0] === cmd);
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

function open() {
  const onSaved = vi.fn();
  const onCancel = vi.fn();
  const onDone = vi.fn();
  render(Compose, { accountId: "a", initial: fromStoredDraft(stored), onDone, onCancel, onSaved });
  return { onSaved, onCancel, onDone };
}

describe("#193 Server-Entwurf bearbeiten", () => {
  it("speichert ohne eigene Änderung nichts neu", async () => {
    const f = open();
    await wait(1800);
    expect(calls("save_draft")).toHaveLength(0);
    await fireEvent.click(screen.getByTestId("entwurf-schliessen"));
    await wait(50);
    expect(calls("save_draft")).toHaveLength(0);
    expect(calls("save_server_draft")).toHaveLength(1);
    expect(f.onSaved).toHaveBeenCalled();
  });

  it("speichert Änderungen unter derselben Kennung, Bcc bleibt Bcc, sendet nichts", async () => {
    const f = open();
    await fireEvent.input(screen.getByTestId("betreff"), { target: { value: "Angebot 2" } });
    await fireEvent.click(screen.getByTestId("entwurf-schliessen"));
    await wait(50);
    expect(calls("save_draft")[0]![1]).toMatchObject({ id: 7, draft: { subject: "Angebot 2" } });
    expect(calls("save_server_draft")[0]![1]).toEqual({
      accountId: "a",
      id: 7,
      addresses: { to: ["bob@example.org"], cc: [], bcc: ["geheim@example.org"], fromEmail: null },
    });
    expect(calls("send_message")).toHaveLength(0);
    expect(f.onSaved).toHaveBeenCalled();
  });

  it("bleibt bei einem Fehler offen und erlaubt die Wiederholung", async () => {
    saveFails = true;
    const f = open();
    await fireEvent.click(screen.getByTestId("entwurf-schliessen"));
    await wait(50);
    expect(screen.getByText("Server nicht erreichbar.")).toBeTruthy();
    expect(f.onSaved).not.toHaveBeenCalled();
    saveFails = false;
    await fireEvent.click(screen.getByTestId("entwurf-schliessen"));
    await wait(50);
    expect(f.onSaved).toHaveBeenCalledTimes(1);
  });

  it("nennt Verwerfen „Änderungen verwerfen“", () => {
    open();
    expect(screen.getByTestId("verwerfen").textContent).toContain("Änderungen verwerfen");
  });

  it("öffnet in der Liste per Doppelklick und Kontextmenü, Einfachklick zeigt nur an", async () => {
    const onopen = vi.fn();
    const onedit = vi.fn();
    const row = {
      id: 3,
      subject: "Angebot",
      from: "alice@example.org",
      date: 0,
      seen: true,
      flagged: false,
      encrypted: false,
      hasAttachments: false,
      preview: "",
    };
    render(MessageList, {
      title: "Entwürfe",
      subtitle: "",
      messages: [row as never],
      selectedId: null,
      readerCollapsed: false,
      onopen,
      ontogglereader: () => {},
      onedit,
    });
    const item = screen.getByRole("option");
    await fireEvent.click(item);
    expect(onopen).toHaveBeenCalled();
    expect(onedit).not.toHaveBeenCalled();
    await fireEvent.dblClick(item);
    expect(onedit).toHaveBeenLastCalledWith(3);
    await fireEvent.keyDown(item, { key: "F10", shiftKey: true });
    await fireEvent.click(await screen.findByTestId("ctx-entwurf-bearbeiten"));
    expect(onedit).toHaveBeenCalledTimes(2);
  });
});
