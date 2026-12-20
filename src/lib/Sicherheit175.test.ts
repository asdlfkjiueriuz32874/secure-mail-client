// Sicherheitsbefunde #175–#184 in der Oberfläche: Datenschlüssel erneuern
// (Passwortwechsel, Token entfernen, eigene Aktion), Hinweis auf Restdaten
// beim Zurücksetzen, Remote-Wipe nur mit Erfolgsmeldung bei Erfolg,
// Obergrenze für Remote-Wipe. Nur synthetische Daten.
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WipeEvent } from "./api";

let wipeCb: ((e: WipeEvent) => void) | null = null;
let initialized = true;
const token = { id: "0011223344556677", kind: "fido2-hmac-secret", label: "Token2 Büro", device: "abcd", slot: 0 };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized, unlocked: initialized, autoLockMinutes: 15 })),
    onLocked: vi.fn(async () => () => {}),
    onRelayWipe: vi.fn(async (cb: (e: WipeEvent) => void) => {
      wipeCb = cb;
      return () => {};
    }),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    uiPreferencesSet: vi.fn(async (p: unknown) => p),
    listAccounts: vi.fn(async () => []),
    listFolders: vi.fn(async () => []),
    listMessages: vi.fn(async () => []),
    mailSyncInfo: vi.fn(async () => []),
    onSync: vi.fn(async () => () => {}),
    uiSelectionGet: vi.fn(async () => null),
    mailtoTake: vi.fn(async () => null),
    onMailto: vi.fn(async () => () => {}),
    relayGet: vi.fn(async () => ({ enabled: true, url: "wss://relay.example.org/v1/tunnel", pin: null, hasToken: true, tokenStored: true })),
    relayStatus: vi.fn(async () => ({ state: "connected", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    relayWipeLog: vi.fn(async () => [
      { at: 1_797_000_000, scope: "all", accounts: 0, dav: 0, failed: 0, id: "w-0123456789abcdef", refused: true, complete: false },
      { at: 1_796_000_000, scope: "managed", accounts: 1, dav: 0, failed: 1, id: "w-fedcba9876543210", complete: false },
    ]),
    relayWipeLimitGet: vi.fn(async () => "all"),
    relayWipeLimitSet: vi.fn(async (_p: string, l: string) => l),
    changePassword: vi.fn(async () => {}),
    vaultRotateKey: vi.fn(async () => {}),
    hwtokenStatus: vi.fn(async () => ({ factors: [token], present: [], systemDialog: false })),
    hwtokenRemove: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import App from "../App.svelte";
import Settings from "./Settings.svelte";
import HwTokenSettings from "./HwTokenSettings.svelte";
import RotateKeySettings from "./RotateKeySettings.svelte";
import RelaySettings from "./RelaySettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  wipeCb = null;
  initialized = true;
  vi.mocked(api.status).mockImplementation(async () => ({ initialized, unlocked: initialized, autoLockMinutes: 15 }));
});
afterEach(cleanup);

async function sicherheit() {
  render(Settings, { autoLockMinutes: 15 });
  await fireEvent.click(screen.getByRole("tab", { name: "Sicherheit" }));
}

describe("#176 Datenschlüssel erneuern", () => {
  it("Passwortwechsel erneuert standardmäßig auch den Datenschlüssel", async () => {
    await sicherheit();
    const haken = screen.getByTestId("passwort-erneuern") as HTMLInputElement;
    expect(haken.checked).toBe(true);
    const form = haken.closest("form")!;
    const felder = [...form.querySelectorAll<HTMLInputElement>('input[type="password"]')];
    expect(felder).toHaveLength(3);
    const werte = ["alt-passwort-test", "neues-passwort-test", "neues-passwort-test"];
    for (const [i, f] of felder.entries()) await fireEvent.input(f, { target: { value: werte[i] } });
    await fireEvent.submit(form);
    await waitFor(() => expect(api.vaultRotateKey).toHaveBeenCalledWith("neues-passwort-test"));
    expect(api.changePassword).toHaveBeenCalledWith("alt-passwort-test", "neues-passwort-test", "neues-passwort-test");
    expect(vi.mocked(api.changePassword).mock.invocationCallOrder[0] ?? Infinity).toBeLessThan(
      vi.mocked(api.vaultRotateKey).mock.invocationCallOrder[0] ?? -Infinity,
    );
    expect((await screen.findByRole("status")).textContent).toContain("Datenschlüssel erneuert");
  });

  it("ohne Haken nur Neuverpacken", async () => {
    await sicherheit();
    const haken = screen.getByTestId("passwort-erneuern") as HTMLInputElement;
    await fireEvent.click(haken);
    expect(haken.checked).toBe(false);
    const form = haken.closest("form")!;
    const felder = form.querySelectorAll<HTMLInputElement>('input[type="password"]');
    for (const f of felder) await fireEvent.input(f, { target: { value: "neues-passwort-test" } });
    await fireEvent.submit(form);
    await waitFor(() => expect(api.changePassword).toHaveBeenCalled());
    expect(api.vaultRotateKey).not.toHaveBeenCalled();
    expect((await screen.findByRole("status")).textContent).toBe("Passwort geändert.");
  });

  it("scheitert die Erneuerung, steht das klar da", async () => {
    vi.mocked(api.vaultRotateKey).mockRejectedValueOnce("Der Tresor ist gesperrt.");
    await sicherheit();
    const form = (screen.getByTestId("passwort-erneuern") as HTMLInputElement).closest("form")!;
    for (const f of form.querySelectorAll<HTMLInputElement>('input[type="password"]')) {
      await fireEvent.input(f, { target: { value: "neues-passwort-test" } });
    }
    await fireEvent.submit(form);
    await waitFor(() =>
      expect(screen.getAllByRole("alert").some((a) => a.textContent?.includes("Datenschlüssel aber nicht erneuert"))).toBe(true),
    );
  });

  it("eigene Aktion „Bei Verdacht“ nur mit Passwort", async () => {
    const onrotated = vi.fn();
    render(RotateKeySettings, { onrotated });
    const los = screen.getByTestId("erneuern-los") as HTMLButtonElement;
    expect(los.disabled).toBe(true);
    expect(screen.getByText(/Alle\s+Hardware-Token werden entfernt/)).toBeTruthy();
    expect(screen.getByText(/Ältere vollständige Sicherungen/)).toBeTruthy();
    await fireEvent.input(screen.getByTestId("erneuern-passwort"), { target: { value: "master-pw" } });
    await fireEvent.submit(screen.getByTestId("erneuern"));
    await waitFor(() => expect(api.vaultRotateKey).toHaveBeenCalledWith("master-pw"));
    expect(onrotated).toHaveBeenCalledTimes(1);
    expect((screen.getByTestId("erneuern-passwort") as HTMLInputElement).value).toBe("");
  });

  it("Token entfernen erneuert standardmäßig den Datenschlüssel", async () => {
    render(HwTokenSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Token Token2 Büro entfernen" }));
    expect((screen.getByTestId("token-entfernen-erneuern") as HTMLInputElement).checked).toBe(true);
    await fireEvent.input(screen.getByTestId("token-entfernen-passwort"), { target: { value: "master-pw" } });
    await fireEvent.click(screen.getByRole("button", { name: "Entfernen" }));
    await waitFor(() => expect(api.vaultRotateKey).toHaveBeenCalledWith("master-pw"));
    expect(api.hwtokenRemove).toHaveBeenCalledWith("master-pw", token.id);
    expect((await screen.findByRole("status")).textContent).toContain("Datenschlüssel erneuert");
  });
});

describe("#181 Zurücksetzen", () => {
  it("nennt Restdaten-Grenzen und empfiehlt Festplattenverschlüsselung", async () => {
    vi.mocked(api.status).mockResolvedValue({ initialized: true, unlocked: false, autoLockMinutes: 15 });
    render(App);
    await fireEvent.click(await screen.findByTestId("passwort-vergessen"));
    const t = screen.getByTestId("zuruecksetzen-restdaten").textContent ?? "";
    expect(t).toContain("sicheres Überschreiben ist nicht garantiert");
    expect(t).toContain("SSDs");
    expect(t).toContain("Festplattenverschlüsselung");
    expect(t).toContain("Ältere Sicherungen");
  });
});

describe("#184 Remote-Wipe", () => {
  it("„all“ unvollständig: keine Meldung „alles gelöscht“, Fehler sichtbar", async () => {
    render(App);
    await waitFor(() => expect(wipeCb).not.toBeNull());
    // Der Kern hat vor dem (gescheiterten) Löschen gesperrt.
    vi.mocked(api.status).mockResolvedValue({ initialized: true, unlocked: false, autoLockMinutes: 15 });
    wipeCb!({ scope: "all", accounts: 1, dav: 0, failed: 1, complete: false, vaultDeleted: false });
    const fehler = await screen.findByRole("alert");
    expect(fehler.textContent).toContain("NICHT gelöscht");
    expect(screen.queryByText(/alle lokalen Daten wurden gelöscht/)).toBeNull();
  });

  it("Protokoll zeigt abgelehnte und unvollständige Anweisungen", async () => {
    render(RelaySettings);
    const liste = await screen.findByTestId("relay-wipe-protokoll");
    const zeilen = within(liste).getAllByRole("listitem").map((l) => l.textContent ?? "");
    expect(zeilen[0]).toContain("abgelehnt");
    expect(zeilen[1]).toContain("unvollständig");
  });

  it("Obergrenze ändern nur mit Master-Passwort", async () => {
    render(RelaySettings);
    const wahl = (await screen.findByTestId("wipe-grenze-wahl")) as HTMLSelectElement;
    expect(wahl.value).toBe("all");
    expect(screen.queryByTestId("wipe-grenze-passwort")).toBeNull();
    await fireEvent.change(wahl, { target: { value: "managed" } });
    const los = screen.getByTestId("wipe-grenze-speichern") as HTMLButtonElement;
    expect(los.disabled).toBe(true);
    await fireEvent.input(screen.getByTestId("wipe-grenze-passwort"), { target: { value: "master-pw" } });
    await fireEvent.submit(screen.getByTestId("wipe-grenze"));
    await waitFor(() => expect(api.relayWipeLimitSet).toHaveBeenCalledWith("master-pw", "managed"));
  });
});
