// Mitteilungen: Einstellungen für neue E-Mails und Erinnerungen,
// Standard-Erinnerung in „Kalender & Kontakte“.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const start = { mail: true, mailLocked: true, reminders: true, remindersLocked: true, defaultAlarm: null };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    notifyPreferencesGet: vi.fn(async () => ({ ...start })),
    notifyPreferencesSet: vi.fn(async (p: unknown) => p),
    davListAccounts: vi.fn(async () => []),
    davListCollections: vi.fn(async () => []),
  };
});

import * as api from "./api";
import DavAccounts from "./DavAccounts.svelte";
import Notifications from "./Notifications.svelte";

afterEach(() => {
  cleanup();
  vi.mocked(api.notifyPreferencesSet).mockClear();
});

describe("Mitteilungen", () => {
  it("schaltet Mitteilungen im gesperrten Zustand ab", async () => {
    render(Notifications);
    const box = (await screen.findByTestId("n-mail-gesperrt")) as HTMLInputElement;
    expect(box.checked).toBe(true);
    await fireEvent.click(box);
    await waitFor(() =>
      expect(api.notifyPreferencesSet).toHaveBeenCalledWith({ ...start, mailLocked: false }),
    );
  });

  it("Erinnerungen aus: gesperrte Erinnerung nicht wählbar", async () => {
    vi.mocked(api.notifyPreferencesGet).mockResolvedValueOnce({ ...start, reminders: false });
    render(Notifications);
    const box = (await screen.findByTestId("n-termine-gesperrt")) as HTMLInputElement;
    expect(box.disabled).toBe(true);
  });

  it("Standard-Erinnerung: keine, 15 Minuten, 1 Stunde", async () => {
    render(DavAccounts);
    const sel = (await screen.findByTestId("std-erinnerung")) as HTMLSelectElement;
    expect([...sel.options].map((o) => o.textContent)).toEqual(["keine", "15 Minuten vorher", "1 Stunde vorher"]);
    expect(sel.value).toBe("");
    await fireEvent.change(sel, { target: { value: "15" } });
    await waitFor(() =>
      expect(api.notifyPreferencesSet).toHaveBeenCalledWith({ ...start, defaultAlarm: 15 }),
    );
  });
});
