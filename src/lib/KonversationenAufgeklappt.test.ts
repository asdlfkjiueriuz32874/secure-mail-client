// #136: Konversationen anfangs auf- oder zugeklappt (Einstellung, Standard
// zugeklappt). Handänderungen wirken weiter; Einstellung nur bei
// eingeschalteter Konversationsansicht bedienbar.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let viewOn = true;
let expandOn = false;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    conversationViewGet: vi.fn(async () => viewOn),
    conversationViewSet: vi.fn(async (on: boolean) => on),
    conversationExpandGet: vi.fn(async () => expandOn),
    conversationExpandSet: vi.fn(async (on: boolean) => on),
  };
});

import * as api from "./api";
import MessageList from "./MessageList.svelte";
import ConversationSettings from "./ConversationSettings.svelte";
import { conversation } from "./conversation.svelte";

const row = (id: number, subject: string, date: number): api.MessageRow => ({
  id, subject, from: `Bob <bob${id}@example.org>`, date, seen: true, flagged: false, answered: false,
  hasAttachments: false, size: 100, state: "ok", preview: `Text ${id}`, encrypted: false, labels: [],
});

const messages = [row(4, "Re: Plan (2)", 4000), row(9, "Anderes", 3000), row(3, "Re: Plan", 2000), row(1, "Plan", 1000)];
const threads = new Map([
  [3, 1],
  [4, 1],
]);

function list(props: Record<string, unknown> = {}) {
  return render(MessageList, {
    title: "Posteingang", subtitle: "", messages, selectedId: null, readerCollapsed: false,
    onopen: vi.fn(), ontogglereader: () => {}, threads, ...props,
  });
}

const ids = () => [...document.querySelectorAll<HTMLElement>("[data-id]")].map((e) => Number(e.dataset.id));

beforeEach(() => {
  viewOn = true;
  expandOn = false;
  conversation.on = false;
  conversation.expanded = false;
  vi.mocked(api.conversationExpandSet).mockClear();
});
afterEach(cleanup);

describe("Konversationen anfangs auf- oder zugeklappt (#136)", () => {
  it("Standard: zugeklappt", () => {
    list();
    expect(ids()).toEqual([1, 9]);
  });

  it("aufgeklappt: Antworten sofort sichtbar, Zuklappen per Hand wirkt", async () => {
    list({ expandAll: true });
    expect(ids()).toEqual([1, 3, 4, 9]);
    const head = document.querySelector<HTMLElement>('[data-id="1"]')!;
    expect(head.getAttribute("aria-expanded")).toBe("true");
    await fireEvent.click(screen.getByTestId("konversation-klappen"));
    expect(ids()).toEqual([1, 9]);
    expect(head.getAttribute("aria-expanded")).toBe("false");
  });

  it("Wechsel der Einstellung verwirft Handänderungen", async () => {
    const r = list();
    await fireEvent.click(screen.getByTestId("konversation-klappen"));
    expect(ids()).toEqual([1, 3, 4, 9]);
    await r.rerender({ expandAll: true });
    await waitFor(() => expect(ids()).toEqual([1, 3, 4, 9]));
    await r.rerender({ expandAll: false });
    await waitFor(() => expect(ids()).toEqual([1, 9]));
  });

  it("Einstellung speichert und lädt", async () => {
    render(ConversationSettings);
    const sel = (await screen.findByTestId("konversationen-start")) as HTMLSelectElement;
    await waitFor(() => expect(sel.disabled).toBe(false));
    expect(sel.value).toBe("closed");
    await fireEvent.change(sel, { target: { value: "open" } });
    await waitFor(() => expect(api.conversationExpandSet).toHaveBeenCalledWith(true));
    expect(conversation.expanded).toBe(true);
    expect(sel.value).toBe("open");
  });

  it("ohne Konversationsansicht nicht bedienbar", async () => {
    viewOn = false;
    expandOn = true;
    render(ConversationSettings);
    const sel = (await screen.findByTestId("konversationen-start")) as HTMLSelectElement;
    await waitFor(() => expect(sel.value).toBe("open"));
    expect(sel.disabled).toBe(true);
    expect(api.conversationExpandSet).not.toHaveBeenCalled();
  });
});
