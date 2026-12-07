// Feature 28: Aktualisierung beim Start – Einstellung, Status, Neustart,
// dezenter Hinweis (einmal je Version).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateState } from "./api";

let emit: ((s: UpdateState) => void) | null = null;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    updateStatus: vi.fn(async () => ({ enabled: true, status: { state: "current" } })),
    updateSetEnabled: vi.fn(async (enabled: boolean) => ({ enabled, status: { state: "current" } })),
    updateRestart: vi.fn(async () => {}),
    updateOpenPackage: vi.fn(async () => {}),
    onUpdate: vi.fn(async (cb: (s: UpdateState) => void) => {
      emit = cb;
      return () => {
        if (emit === cb) emit = null;
      };
    }),
  };
});

import * as api from "./api";
import UpdateSettings from "./UpdateSettings.svelte";
import UpdateNotice from "./UpdateNotice.svelte";
import Toasts from "./Toasts.svelte";
import { toasts } from "./toast.svelte";
import { updateNotice, updateText } from "./update";

beforeEach(() => {
  vi.clearAllMocks();
  toasts.splice(0, toasts.length);
  emit = null;
});
afterEach(cleanup);

describe("Einstellungen → Aktualisierung", () => {
  it("Schalter beim Start, Standard an, speichert über den Kern", async () => {
    render(UpdateSettings);
    const box = (await screen.findByTestId("update-beim-start")) as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(screen.getByTestId("update-status").textContent).toContain("neuesten Stand");
    await fireEvent.click(box);
    expect(api.updateSetEnabled).toHaveBeenCalledWith(false);
    await waitFor(() => expect(box.checked).toBe(false));
  });

  it("bereit: Hinweis und Neustart nur auf Knopfdruck", async () => {
    vi.mocked(api.updateStatus).mockResolvedValueOnce({ enabled: true, status: { state: "ready", version: "0.0.21" } });
    render(UpdateSettings);
    expect((await screen.findByTestId("update-status")).textContent).toContain("Version 0.0.21");
    expect(api.updateRestart).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByTestId("update-neustart"));
    expect(api.updateRestart).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("update-paket")).toBeNull();
  });

  it("Neustart fehlgeschlagen: Fehler wird angezeigt", async () => {
    vi.mocked(api.updateStatus).mockResolvedValueOnce({ enabled: true, status: { state: "ready", version: "0.0.21" } });
    vi.mocked(api.updateRestart).mockRejectedValueOnce("Es liegt kein Update bereit.");
    render(UpdateSettings);
    await fireEvent.click(await screen.findByTestId("update-neustart"));
    expect((await screen.findByRole("alert")).textContent).toContain("kein Update bereit");
  });

  it("Debian-Paket: nur „Paket öffnen“, kein Neustart", async () => {
    vi.mocked(api.updateStatus).mockResolvedValueOnce({ enabled: true, status: { state: "manual", version: "0.0.21" } });
    render(UpdateSettings);
    await fireEvent.click(await screen.findByTestId("update-paket"));
    expect(api.updateOpenPackage).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("update-neustart")).toBeNull();
  });

  it("Status folgt den Ereignissen des Kerns", async () => {
    render(UpdateSettings);
    await screen.findByTestId("update-status");
    await waitFor(() => expect(emit).not.toBeNull());
    emit!({ state: "downloading", version: "0.0.22" });
    await waitFor(() => expect(screen.getByTestId("update-status").textContent).toContain("wird geladen"));
    emit!({ state: "ready", version: "0.0.22" });
    expect(await screen.findByTestId("update-neustart")).toBeTruthy();
  });

  it("Entwicklungsversion: kein Schalter, nur Hinweis", async () => {
    vi.mocked(api.updateStatus).mockResolvedValueOnce({ enabled: true, status: { state: "unsupported" } });
    render(UpdateSettings);
    expect((await screen.findByTestId("update-status")).textContent).toContain("sucht nicht nach Updates");
    expect(screen.queryByTestId("update-beim-start")).toBeNull();
  });

  it("Kern nicht erreichbar: Karte bleibt leer, kein Fehler", async () => {
    vi.mocked(api.updateStatus).mockRejectedValueOnce("Interner Fehler.");
    render(UpdateSettings);
    await Promise.resolve();
    expect(screen.queryByTestId("update-beim-start")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("Hinweis im Fenster", () => {
  it("zeigt bereitliegendes Update einmal je Version", async () => {
    vi.mocked(api.updateStatus).mockResolvedValue({ enabled: true, status: { state: "ready", version: "0.0.31" } });
    render(Toasts);
    const first = render(UpdateNotice);
    await waitFor(() => expect(screen.getByTestId("toasts").textContent).toContain("Version 0.0.31"));
    expect(toasts.length).toBe(1);
    // Nach Sperren/Entsperren erneut eingebunden: kein zweiter Hinweis.
    first.unmount();
    render(UpdateNotice);
    await Promise.resolve();
    await Promise.resolve();
    expect(toasts.length).toBe(1);
    // Neue Version per Ereignis: neuer Hinweis.
    await waitFor(() => expect(emit).not.toBeNull());
    emit!({ state: "ready", version: "0.0.32" });
    expect(toasts.length).toBe(2);
    // Suche/Download/aktuell: kein Hinweis.
    emit!({ state: "checking" });
    emit!({ state: "downloading", version: "0.0.33" });
    emit!({ state: "current" });
    expect(toasts.length).toBe(2);
  });

  it("Texte ohne Inhalte aus Mails, nur Version und Grund", () => {
    expect(updateNotice({ state: "current" })).toBeNull();
    expect(updateNotice({ state: "error", reason: "offline" })).toBeNull();
    expect(updateText({ state: "failed", version: "1.0.0", reason: "keine Schreibrechte im Programmordner" })).toContain(
      "keine Schreibrechte",
    );
    expect(updateText({ state: "off" })).toContain("ausgeschaltet");
  });
});
