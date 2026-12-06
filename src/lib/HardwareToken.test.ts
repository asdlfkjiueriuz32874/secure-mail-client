// Hardware-Token (FIDO2, PIN Pflicht): Entsperren im Sperrbildschirm nur,
// wenn ein Token eingerichtet ist; Einrichten und Entfernen mit
// Master-Passwort; Fehler des Tokens erscheinen, Eingaben werden geleert.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const token = { id: "0123456789abcdef", kind: "fido2-hmac-secret" as const, label: "Token2 Büro", device: "ab", slot: 0 };

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    status: vi.fn(async () => ({ initialized: true, unlocked: false, autoLockMinutes: 15 })),
    onLocked: vi.fn(async () => () => {}),
    uiPreferencesGet: vi.fn(async () => ({ theme: "system", listWidth: 340, readerCollapsed: false })),
    hwtokenStatus: vi.fn(async () => ({ factors: [token], present: ["Token2 FIDO2"], systemDialog: false })),
    hwtokenAdd: vi.fn(async (_pw: string, _pin: string, label: string) => ({ ...token, label })),
    hwtokenRemove: vi.fn(async () => {}),
    unlockHwtoken: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import App from "../App.svelte";
import HwTokenSettings from "./HwTokenSettings.svelte";

beforeEach(() => vi.clearAllMocks());
afterEach(cleanup);

describe("Sperrbildschirm", () => {
  it("bietet das Entsperren mit Token an und leert die PIN", async () => {
    vi.mocked(api.unlockHwtoken).mockRejectedValueOnce("PIN falsch. Noch 7 Versuche.");
    render(App);
    const pin = (await screen.findByTestId("token-pin")) as HTMLInputElement;
    await fireEvent.input(pin, { target: { value: "4711" } });
    await fireEvent.click(screen.getByRole("button", { name: "Mit Token entsperren" }));
    await waitFor(() => expect(api.unlockHwtoken).toHaveBeenCalledWith("4711"));
    expect((await screen.findByRole("alert")).textContent).toContain("Noch 7 Versuche");
    expect(pin.value).toBe("");
  });

  it("ohne eingerichteten Token kein Token-Bereich", async () => {
    vi.mocked(api.hwtokenStatus).mockResolvedValueOnce({ factors: [], present: [], systemDialog: false });
    render(App);
    await screen.findByText("Gesperrt");
    await waitFor(() => expect(api.hwtokenStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("token-entsperren")).toBeNull();
  });
});

describe("Einstellungen: Hardware-Token", () => {
  it("einrichten mit Master-Passwort und PIN", async () => {
    render(HwTokenSettings);
    await waitFor(() => expect(screen.getByTestId("token-geraet").textContent).toContain("Token2 FIDO2"));
    await fireEvent.input(screen.getByTestId("token-name"), { target: { value: "Neu" } });
    await fireEvent.input(screen.getByTestId("token-passwort"), { target: { value: "master-pw" } });
    await fireEvent.input(screen.getByTestId("token-pin-neu"), { target: { value: "1234" } });
    expect((screen.getByTestId("token-pin-neu") as HTMLInputElement).required).toBe(true);
    await fireEvent.submit(screen.getByTestId("token-einrichten"));
    await waitFor(() => expect(api.hwtokenAdd).toHaveBeenCalledWith("master-pw", "1234", "Neu"));
    expect((await screen.findByRole("status")).textContent).toContain("„Neu“ eingerichtet");
    expect((screen.getByTestId("token-passwort") as HTMLInputElement).value).toBe("");
    expect((screen.getByTestId("token-pin-neu") as HTMLInputElement).value).toBe("");
  });

  it("Fehler des Tokens erscheint (keine PIN gesetzt)", async () => {
    vi.mocked(api.hwtokenAdd).mockRejectedValueOnce("Auf dem Token ist keine PIN gesetzt.");
    render(HwTokenSettings);
    await screen.findByTestId("token-liste");
    await fireEvent.input(screen.getByTestId("token-name"), { target: { value: "X" } });
    await fireEvent.input(screen.getByTestId("token-passwort"), { target: { value: "pw" } });
    await fireEvent.input(screen.getByTestId("token-pin-neu"), { target: { value: "1234" } });
    await fireEvent.submit(screen.getByTestId("token-einrichten"));
    expect((await screen.findByRole("alert")).textContent).toContain("keine PIN gesetzt");
  });

  it("entfernen nur mit Master-Passwort", async () => {
    render(HwTokenSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Token Token2 Büro entfernen" }));
    await fireEvent.input(screen.getByTestId("token-entfernen-passwort"), { target: { value: "master-pw" } });
    await fireEvent.click(screen.getByRole("button", { name: "Entfernen" }));
    await waitFor(() => expect(api.hwtokenRemove).toHaveBeenCalledWith("master-pw", token.id));
  });
});

describe("Windows (Systemdialog)", () => {
  it("Entsperren ohne PIN-Feld in der App", async () => {
    vi.mocked(api.hwtokenStatus).mockResolvedValue({ factors: [token], present: [], systemDialog: true });
    render(App);
    const form = await screen.findByTestId("token-entsperren");
    expect(form.textContent).toContain("Windows fragt");
    expect(screen.queryByTestId("token-pin")).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Mit Token entsperren" }));
    await waitFor(() => expect(api.unlockHwtoken).toHaveBeenCalledWith(""));
  });

  it("Einrichten ohne PIN-Feld, Hinweis auf Windows", async () => {
    vi.mocked(api.hwtokenStatus).mockResolvedValue({ factors: [], present: [], systemDialog: true });
    render(HwTokenSettings);
    await waitFor(() => expect(screen.getByTestId("token-geraet").textContent).toContain("Windows führt"));
    expect(screen.queryByTestId("token-pin-neu")).toBeNull();
    await fireEvent.input(screen.getByTestId("token-name"), { target: { value: "Büro" } });
    await fireEvent.input(screen.getByTestId("token-passwort"), { target: { value: "master-pw" } });
    await fireEvent.submit(screen.getByTestId("token-einrichten"));
    await waitFor(() => expect(api.hwtokenAdd).toHaveBeenCalledWith("master-pw", "", "Büro"));
  });
});
