// Feature 33: Konversationsansicht. Standard Einzelnachrichten; mit
// Zuordnung Nachricht → Wurzel gruppiert, ein-/ausklappbar per Maus und
// Tastatur (tree/treeitem, aria-expanded, aria-level); Einstellung.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    conversationViewGet: vi.fn(async () => false),
    conversationViewSet: vi.fn(async (on: boolean) => on),
  };
});

import * as api from "./api";
import MessageList from "./MessageList.svelte";
import ConversationSettings from "./ConversationSettings.svelte";

const row = (id: number, subject: string, date: number, seen = true): api.MessageRow => ({
  id, subject, from: `Bob <bob${id}@example.org>`, date, seen, flagged: false, answered: false,
  hasAttachments: false, size: 100, state: "ok", preview: `Text ${id}`, encrypted: false, labels: [],
});

// Neueste zuerst (wie aus dem Kern): a2, x, a1, r.
const messages = [row(4, "Re: Plan (2)", 4000, false), row(9, "Anderes", 3000), row(3, "Re: Plan", 2000), row(1, "Plan", 1000)];
const threads = new Map([
  [3, 1],
  [4, 1],
]);

function list(props: Record<string, unknown> = {}) {
  const onopen = vi.fn();
  const r = render(MessageList, {
    title: "Posteingang", subtitle: "", messages, selectedId: null, readerCollapsed: false,
    onopen, ontogglereader: () => {}, threads, ...props,
  });
  return { ...r, onopen };
}

const ids = () => [...document.querySelectorAll<HTMLElement>("[data-id]")].map((e) => Number(e.dataset.id));
const item = (id: number) => document.querySelector<HTMLElement>(`[data-id="${id}"]`)!;

afterEach(cleanup);

describe("Konversationsansicht", () => {
  it("Standard: Einzelnachrichten als Liste", () => {
    list({ threads: null });
    expect(screen.getByRole("listbox")).toBeTruthy();
    expect(screen.queryByRole("tree")).toBeNull();
    expect(ids()).toEqual([4, 9, 3, 1]);
  });

  it("gruppiert unter der Wurzel, eingeklappt, mit Anzahl und ungelesenen", async () => {
    list();
    expect(screen.getByRole("tree")).toBeTruthy();
    // Konversation steht an der Stelle ihrer jüngsten Nachricht, oben die Wurzel.
    expect(ids()).toEqual([1, 9]);
    expect(item(1).getAttribute("role")).toBe("treeitem");
    expect(item(1).getAttribute("aria-expanded")).toBe("false");
    expect(item(1).getAttribute("aria-level")).toBe("1");
    expect(item(9).hasAttribute("aria-expanded")).toBe(false);
    expect(screen.getByTestId("konversation-anzahl").textContent).toContain("3");
    expect(screen.getByTestId("konversation-anzahl").textContent).toContain("1 ungelesen");
    // Aufklappen per Maus: Antworten chronologisch, eingerückt (Ebene 2).
    await fireEvent.click(screen.getByTestId("konversation-klappen"));
    expect(ids()).toEqual([1, 3, 4, 9]);
    expect(item(1).getAttribute("aria-expanded")).toBe("true");
    expect(item(3).getAttribute("aria-level")).toBe("2");
    expect(item(4).classList.contains("child")).toBe(true);
    await fireEvent.click(screen.getByTestId("konversation-klappen"));
    expect(ids()).toEqual([1, 9]);
  });

  it("Tastatur: → aufklappen, ↓ öffnet die Antwort, ← zur Wurzel, ← zuklappen", async () => {
    const { onopen, rerender } = list({ selectedId: 1 });
    const tree = screen.getByRole("tree");
    item(1).focus();
    await fireEvent.keyDown(tree, { key: "ArrowRight" });
    expect(ids()).toEqual([1, 3, 4, 9]);
    await fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(onopen).toHaveBeenLastCalledWith(expect.objectContaining({ id: 3 }));
    await rerender({ selectedId: 3 });
    item(3).focus();
    await fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(onopen).toHaveBeenLastCalledWith(expect.objectContaining({ id: 1 }));
    await rerender({ selectedId: 1 });
    item(1).focus();
    await fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(ids()).toEqual([1, 9]);
    // ↓ auf eingeklappter Konversation springt zur nächsten Konversation.
    await fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(onopen).toHaveBeenLastCalledWith(expect.objectContaining({ id: 9 }));
  });

  it("geöffnete Antwort klappt ihre Konversation auf", async () => {
    list({ selectedId: 4 });
    await waitFor(() => expect(ids()).toEqual([1, 3, 4, 9]));
    expect(item(4).getAttribute("aria-selected")).toBe("true");
    // Zuklappen per Hand wirkt trotzdem.
    await fireEvent.click(screen.getByTestId("konversation-klappen"));
    expect(ids()).toEqual([1, 9]);
  });

  it("Suche bleibt flach", () => {
    list({ query: "plan" });
    expect(screen.getByRole("listbox")).toBeTruthy();
    expect(ids()).toEqual([4, 9, 3, 1]);
  });

  it("Einstellung schaltet um (Standard aus)", async () => {
    render(ConversationSettings);
    const box = (await screen.findByTestId("konversationen")) as HTMLInputElement;
    await waitFor(() => expect(api.conversationViewGet).toHaveBeenCalled());
    expect(box.checked).toBe(false);
    await fireEvent.click(box);
    await waitFor(() => expect(api.conversationViewSet).toHaveBeenCalledWith(true));
    expect(box.checked).toBe(true);
  });
});
