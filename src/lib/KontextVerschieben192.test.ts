import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import MessageList from "./MessageList.svelte";

afterEach(cleanup);

const row = (id: number) => ({
  id,
  subject: `Nachricht ${id}`,
  from: "bob@example.org",
  date: 0,
  seen: true,
  flagged: false,
  encrypted: false,
  hasAttachments: false,
  preview: "",
});
const targets = [
  { id: 3, label: "Projekte" },
  { id: 4, label: "Projekte/Angebote" },
];

function show(over: Record<string, unknown> = {}) {
  const onmove = vi.fn();
  const moveTargetsFor = vi.fn(() => ({ targets, hint: "" }));
  render(MessageList, {
    title: "Posteingang",
    subtitle: "",
    messages: [row(1), row(2)] as never,
    selectedId: null,
    readerCollapsed: false,
    onopen: () => {},
    ontogglereader: () => {},
    moveTargetsFor,
    onmove,
    ...over,
  });
  return { onmove, moveTargetsFor, rows: screen.getAllByRole("option") };
}

const tick = () => new Promise((r) => setTimeout(r, 10));

describe("#192 In Ordner verschieben", () => {
  it("Rechtsklick, Untermenü, Ziel wählen; Menü zu und Fokus zurück", async () => {
    const f = show();
    await fireEvent.contextMenu(f.rows[0]!);
    const item = screen.getByTestId("ctx-verschieben");
    expect(item.getAttribute("aria-haspopup")).toBe("menu");
    await fireEvent.click(item);
    await tick();
    expect(item.getAttribute("aria-expanded")).toBe("true");
    const sub = screen.getByRole("menu", { name: "Zielordner" });
    await fireEvent.click(within(sub).getByRole("menuitem", { name: "Projekte/Angebote" }));
    expect(f.onmove).toHaveBeenCalledWith([1], 4);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(f.rows[0]);
  });

  it("Tastatur: Umschalt+F10, Pfeile, Enter, Esc", async () => {
    const f = show();
    f.rows[1]!.focus();
    await fireEvent.keyDown(f.rows[1]!, { key: "F10", shiftKey: true });
    await tick();
    const item = screen.getByTestId("ctx-verschieben");
    item.focus();
    await fireEvent.keyDown(item, { key: "ArrowRight" });
    await tick();
    const sub = screen.getByRole("menu", { name: "Zielordner" });
    const [a, b] = within(sub).getAllByRole("menuitem");
    expect(document.activeElement).toBe(a);
    await fireEvent.keyDown(a!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(b);
    await fireEvent.keyDown(b!, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "Zielordner" })).toBeNull();
    expect(document.activeElement).toBe(item);
    await fireEvent.keyDown(item, { key: "Enter" });
    await tick();
    await fireEvent.click(within(screen.getByRole("menu", { name: "Zielordner" })).getAllByRole("menuitem")[0]!);
    expect(f.onmove).toHaveBeenCalledWith([2], 3);
  });

  it("Mehrfachauswahl wird vollständig übergeben", async () => {
    const f = show({ marked: [1, 2] });
    await fireEvent.contextMenu(f.rows[1]!);
    expect(f.moveTargetsFor).toHaveBeenCalledWith([1, 2]);
    await fireEvent.click(screen.getByTestId("ctx-verschieben"));
    await tick();
    await fireEvent.click(screen.getByRole("menuitem", { name: "Projekte" }));
    expect(f.onmove).toHaveBeenCalledWith([1, 2], 3);
  });

  it("Kontoübergreifend: Hinweis, keine Aktion", async () => {
    const f = show({ moveTargetsFor: () => ({ targets: [], hint: "Verschieben geht nur innerhalb desselben Kontos." }) });
    await fireEvent.contextMenu(f.rows[0]!);
    const item = screen.getByTestId("ctx-verschieben");
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByTestId("ctx-verschieben-hinweis").textContent).toContain("desselben Kontos");
    await fireEvent.click(item);
    await tick();
    expect(screen.queryByRole("menu", { name: "Zielordner" })).toBeNull();
    expect(f.onmove).not.toHaveBeenCalled();
  });

  it("Suchtreffer: ausgegraut mit „folgt“, keine Aktion", async () => {
    const f = show({ query: "angebot" });
    await fireEvent.contextMenu(f.rows[0]!);
    const item = screen.getByTestId("ctx-verschieben");
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(item.textContent).toContain("folgt");
    await fireEvent.click(item);
    await tick();
    expect(screen.queryByRole("menu", { name: "Zielordner" })).toBeNull();
    expect(f.onmove).not.toHaveBeenCalled();
  });
});
