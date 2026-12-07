// Einstellungen → Darstellung → Tastenkürzel: Strg/⌘ + A ist beschrieben.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => []),
    appInfo: vi.fn(async () => ({ version: "0.0.1", runId: null, commit: null })),
    labelsList: vi.fn(async () => []),
  };
});

import Settings from "./Settings.svelte";

afterEach(cleanup);

describe("Tastenkürzel", () => {
  it("nennt Strg/⌘ + A für „alle auswählen“", async () => {
    render(Settings, { autoLockMinutes: 15 });
    await fireEvent.click(screen.getByRole("tab", { name: "Darstellung" }));
    const keys = document.querySelector("dl.keys")!;
    const terms = [...keys.querySelectorAll("dt")].map((d) => d.textContent?.replace(/\s+/g, " ").trim());
    const i = terms.indexOf("Strg/⌘ A");
    expect(i).toBeGreaterThanOrEqual(0);
    expect(keys.querySelectorAll("dd")[i]!.textContent).toContain("alle Nachrichten auswählen");
  });
});
