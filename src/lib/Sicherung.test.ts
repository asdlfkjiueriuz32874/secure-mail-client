// Etappe 16: Sicherung/Wiederherstellung in den Einstellungen und
// „Master-Passwort vergessen“ auf dem Sperrbildschirm.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const inhalt = { accounts: 0, keys: 2, drafts: 1, attachments: 1, outbox: 1, davItems: 0, skipped: 3 };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized: true, unlocked: false, autoLockMinutes: 15 })),
    onLocked: vi.fn(async () => () => {}),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    backupStatus: vi.fn(async () => ({ hasSecret: false, lastBackup: null })),
    backupNewSecret: vi.fn(async () => "ABCD-EFGH-JKLM-NPQR-STUV-WXYZ-2345-6789"),
    backupCreate: vi.fn(async () => ({ done: true, contents: inhalt })),
    backupRestore: vi.fn(async () => ({ done: true, contents: inhalt })),
    vaultReset: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import BackupSettings from "./BackupSettings.svelte";
import App from "../App.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Sicherung", () => {
  it("Geheimnis einrichten: einmal angezeigt, danach ausgeblendet", async () => {
    render(BackupSettings);
    expect((await screen.findByTestId("sicherung-status")).textContent).toContain("Noch kein Wiederherstellungsgeheimnis");
    expect(screen.queryByTestId("sicherung-erstellen")).toBeNull();
    vi.mocked(api.backupStatus).mockResolvedValue({ hasSecret: true, lastBackup: null });
    await fireEvent.click(screen.getByTestId("geheimnis-einrichten"));
    const anzeige = await screen.findByTestId("geheimnis-anzeige");
    expect((anzeige).textContent).toContain("ABCD-EFGH-JKLM-NPQR-STUV-WXYZ-2345-6789");
    expect(api.backupNewSecret).toHaveBeenCalledTimes(1);
    await fireEvent.click(screen.getByTestId("geheimnis-notiert"));
    expect(screen.queryByTestId("geheimnis-anzeige")).toBeNull();
    expect(document.body.textContent).not.toContain("ABCD-EFGH");
    expect(await screen.findByTestId("sicherung-erstellen")).toBeTruthy();
  });

  it("Neues Geheimnis nur nach Bestätigung", async () => {
    vi.mocked(api.backupStatus).mockResolvedValue({ hasSecret: true, lastBackup: 1_796_893_200 });
    render(BackupSettings);
    expect((await screen.findByTestId("sicherung-status")).textContent).toContain("Letzte Sicherung");
    await fireEvent.click(screen.getByTestId("geheimnis-neu"));
    expect(api.backupNewSecret).not.toHaveBeenCalled();
    expect((screen.getByTestId("geheimnis-neu-bestaetigen")).textContent).toContain("Ältere Sicherungen");
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.queryByTestId("geheimnis-neu-bestaetigen")).toBeNull();
    expect(api.backupNewSecret).not.toHaveBeenCalled();
  });

  it("Erstellen und Wiederherstellen melden den Inhalt; Sendeaufträge angehalten", async () => {
    vi.mocked(api.backupStatus).mockResolvedValue({ hasSecret: true, lastBackup: null });
    render(BackupSettings);
    await fireEvent.click(await screen.findByTestId("sicherung-erstellen"));
    expect((await screen.findByRole("status")).textContent).toContain("Sicherung gespeichert: 2 Schlüssel, 1 Entwürfe");

    const knopf = screen.getByTestId("wiederherstellen") as HTMLButtonElement;
    expect(knopf.disabled).toBe(true);
    await fireEvent.input(screen.getByTestId("geheimnis-eingabe"), { target: { value: "abcd efgh" } });
    await fireEvent.click(knopf);
    expect(api.backupRestore).toHaveBeenCalledWith("abcd efgh");
    const s = await screen.findByRole("status");
    expect((s).textContent).toContain("Wiederhergestellt");
    expect((s).textContent).toContain("3 schon vorhandene Einträge");
    expect((s).textContent).toContain("Sendeaufträge sind angehalten");
    expect((screen.getByTestId("geheimnis-eingabe") as HTMLInputElement).value).toBe("");
  });

  it("Falsches Geheimnis: Fehlermeldung, Eingabe bleibt", async () => {
    vi.mocked(api.backupStatus).mockResolvedValue({ hasSecret: true, lastBackup: null });
    vi.mocked(api.backupRestore).mockRejectedValueOnce(
      "Die Sicherung lässt sich nicht öffnen: Wiederherstellungsgeheimnis falsch oder Datei verändert.",
    );
    render(BackupSettings);
    await fireEvent.input(await screen.findByTestId("geheimnis-eingabe"), { target: { value: "falsch" } });
    await fireEvent.click(screen.getByTestId("wiederherstellen"));
    expect((await screen.findByRole("alert")).textContent).toContain("Wiederherstellungsgeheimnis falsch");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("Abgebrochener Dialog: keine Meldung", async () => {
    vi.mocked(api.backupStatus).mockResolvedValue({ hasSecret: true, lastBackup: null });
    vi.mocked(api.backupCreate).mockResolvedValueOnce({ done: false, contents: null });
    render(BackupSettings);
    await fireEvent.click(await screen.findByTestId("sicherung-erstellen"));
    await waitFor(() => expect(api.backupCreate).toHaveBeenCalled());
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("Master-Passwort vergessen", () => {
  it("nur mit Bestätigungswort; danach Einrichtung", async () => {
    render(App);
    await fireEvent.click(await screen.findByTestId("passwort-vergessen"));
    const bereich = screen.getByTestId("zuruecksetzen");
    expect((bereich).textContent).toContain("endgültig");
    expect((bereich).textContent).toContain("Nachrichten auf dem Server bleiben erhalten");
    const los = screen.getByTestId("zuruecksetzen-los") as HTMLButtonElement;
    expect(los.disabled).toBe(true);
    await fireEvent.input(screen.getByTestId("zuruecksetzen-wort"), { target: { value: "zurücksetzen" } });
    expect(los.disabled).toBe(true);
    expect(api.vaultReset).not.toHaveBeenCalled();

    await fireEvent.input(screen.getByTestId("zuruecksetzen-wort"), { target: { value: "ZURÜCKSETZEN" } });
    expect(los.disabled).toBe(false);
    vi.mocked(api.status).mockResolvedValueOnce({ initialized: false, unlocked: false, autoLockMinutes: 15 });
    await fireEvent.click(los);
    expect(api.vaultReset).toHaveBeenCalledWith("ZURÜCKSETZEN");
    expect(await screen.findByRole("heading", { name: "Tresor einrichten" })).toBeTruthy();
    expect((await screen.findByRole("status")).textContent).toContain("Eine Sicherung kannst du danach");
  });

  it("Abbrechen löscht nichts", async () => {
    render(App);
    await fireEvent.click(await screen.findByTestId("passwort-vergessen"));
    await fireEvent.input(screen.getByTestId("zuruecksetzen-wort"), { target: { value: "ZURÜCKSETZEN" } });
    await fireEvent.click(screen.getByRole("button", { name: "Abbrechen" }));
    expect(screen.queryByTestId("zuruecksetzen")).toBeNull();
    expect(api.vaultReset).not.toHaveBeenCalled();
    expect(screen.getByRole("heading", { name: "Gesperrt" })).toBeTruthy();
  });
});
