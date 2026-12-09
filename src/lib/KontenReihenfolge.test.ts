// #150: Konten sortieren wie bei den Regeln; Seitenleiste folgt, die
// automatische Kontofarbe ändert sich durch Umsortieren nicht.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const konto = (id: string, name: string) => ({
  id, name, email: `${id}@example.org`, username: `${id}@example.org`,
  imapHost: "imap.example.org", imapPort: 993, imapSecurity: "tls",
  smtpHost: "smtp.example.org", smtpPort: 465, smtpSecurity: "tls",
});
let liste = [konto("a", "Anna"), konto("b", "Bert"), konto("c", "Carla")];
let farben: Record<string, string> = { b: "red" };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listAccounts: vi.fn(async () => liste),
    reorderAccount: vi.fn(async (id: string, up: boolean) => {
      const i = liste.findIndex((k) => k.id === id);
      const j = up ? i - 1 : i + 1;
      if (j >= 0 && j < liste.length) [liste[i], liste[j]] = [liste[j]!, liste[i]!];
    }),
    relayManaged: vi.fn(async () => ({ accounts: [], dav: [] })),
    accountColorsGet: vi.fn(async () => ({ b: "red" })),
    accountColorSet: vi.fn(async (a: string, c: string | null) => {
      farben = { ...farben, [a]: c ?? "" };
      return farben;
    }),
  };
});

import * as api from "./api";
import Accounts from "./Accounts.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  liste = [konto("a", "Anna"), konto("b", "Bert"), konto("c", "Carla")];
  farben = { b: "red" };
});
afterEach(cleanup);

const namen = () => [...document.querySelectorAll("ul.accounts .acc b")].map((b) => b.textContent);

describe("Konten sortieren (#150)", () => {
  it("nach oben/unten wie bei Regeln, Ränder gesperrt, Ereignis für die Seitenleiste", async () => {
    const gemeldet = vi.fn();
    window.addEventListener(api.ACCOUNTS_CHANGED, gemeldet);
    render(Accounts);
    await waitFor(() => expect(namen()).toEqual(["Anna", "Bert", "Carla"]));
    expect((screen.getByRole("button", { name: "Anna nach oben" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Carla nach unten" }) as HTMLButtonElement).disabled).toBe(true);
    await fireEvent.click(screen.getByRole("button", { name: "Carla nach oben" }));
    await waitFor(() => expect(namen()).toEqual(["Anna", "Carla", "Bert"]));
    expect(api.reorderAccount).toHaveBeenCalledWith("c", true);
    await waitFor(() => expect(gemeldet).toHaveBeenCalledTimes(1));
    expect((await screen.findByRole("status")).textContent).toContain("Reihenfolge geändert");
    window.removeEventListener(api.ACCOUNTS_CHANGED, gemeldet);
  });

  it("automatische Farben werden vor dem Umsortieren festgehalten", async () => {
    render(Accounts);
    await waitFor(() => expect(namen()).toEqual(["Anna", "Bert", "Carla"]));
    await fireEvent.click(screen.getByRole("button", { name: "Anna nach unten" }));
    await waitFor(() => expect(api.reorderAccount).toHaveBeenCalledWith("a", false));
    // Anna Stelle 0 → grün, Carla Stelle 2 → orange; Bert hat schon Rot.
    expect(vi.mocked(api.accountColorSet).mock.calls).toEqual([
      ["a", "green"],
      ["c", "orange"],
    ]);
    const ordnung = vi.mocked(api.accountColorSet).mock.invocationCallOrder.at(-1)!;
    expect(ordnung).toBeLessThan(vi.mocked(api.reorderAccount).mock.invocationCallOrder[0]!);
  });
});
