// Relay (WSS-Tunnel): Statusanzeige in der Fußzeile und Einstellungen.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let push: ((s: import("./api").RelayStatus) => void) | null = null;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    relayStatus: vi.fn(async () => ({ state: "connected", error: null, since: 1 })),
    onRelayStatus: vi.fn(async (cb: (s: import("./api").RelayStatus) => void) => {
      push = cb;
      return () => {};
    }),
    relayGet: vi.fn(async () => ({ enabled: false, url: "", pin: null, hasToken: false, tokenStored: false })),
    relaySet: vi.fn(async () => ({ state: "connected", error: null, since: 2 })),
    relayProbe: vi.fn(async () => ({ state: "connected", error: null, since: 3 })),
    relayForgetToken: vi.fn(async () => ({ state: "disconnected", error: "Relay-Token fehlt", since: 4 })),
  };
});

import * as api from "./api";
import RelayStatus from "./RelayStatus.svelte";
import RelaySettings from "./RelaySettings.svelte";

beforeEach(() => {
  vi.clearAllMocks();
  push = null;
});
afterEach(cleanup);

describe("Relay-Status in der Fußzeile", () => {
  it("grün verbunden, rot getrennt – mit Text, nicht nur Farbe", async () => {
    render(RelayStatus);
    const el = await screen.findByTestId("relay-status");
    expect(el.textContent).toContain("Relay verbunden");
    expect(el.classList.contains("connected")).toBe(true);
    await waitFor(() => expect(push).not.toBeNull());
    push!({ state: "disconnected", error: "Relay nicht erreichbar: nicht erreichbar", since: 5 });
    await waitFor(() => expect(screen.getByTestId("relay-status").textContent).toContain("Relay getrennt"));
    const st = screen.getByTestId("relay-status");
    expect(st.classList.contains("disconnected")).toBe(true);
    expect(st.getAttribute("title")).toContain("nicht direkt verbunden");
    expect(st.getAttribute("role")).toBe("status");
  });

  it("ohne Relay neutral", async () => {
    vi.mocked(api.relayStatus).mockResolvedValueOnce({ state: "off", error: null, since: 0 });
    render(RelayStatus);
    const el = await screen.findByTestId("relay-status");
    expect(el.textContent).toContain("Ohne Relay");
    expect(el.classList.contains("connected")).toBe(false);
    expect(el.classList.contains("disconnected")).toBe(false);
  });

  it("Fehler beim Abfragen lässt die Anzeige leer statt abzustürzen", async () => {
    vi.mocked(api.relayStatus).mockRejectedValueOnce(new Error("x"));
    vi.mocked(api.onRelayStatus).mockRejectedValueOnce(new Error("x"));
    render(RelayStatus);
    await new Promise((r) => setTimeout(r, 0));
    expect(screen.queryByTestId("relay-status")).toBeNull();
  });
});

describe("Relay-Einstellungen", () => {
  it("einschalten ohne Token wird abgewiesen, ohne den Kern aufzurufen", async () => {
    render(RelaySettings);
    await fireEvent.click(await screen.findByTestId("relay-enabled"));
    await fireEvent.input(screen.getByTestId("relay-url"), { target: { value: "wss://relay.example.org" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Relay-Token");
    expect(api.relaySet).not.toHaveBeenCalled();
  });

  it("speichert Adresse, Token und Pin und zeigt den Zustand", async () => {
    render(RelaySettings);
    const token = crypto.randomUUID() + crypto.randomUUID();
    await fireEvent.click(await screen.findByTestId("relay-enabled"));
    await fireEvent.input(screen.getByTestId("relay-url"), { target: { value: " wss://relay.example.org " } });
    await fireEvent.input(screen.getByTestId("relay-token"), { target: { value: token } });
    await fireEvent.input(screen.getByTestId("relay-pin"), { target: { value: "" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() =>
      expect(api.relaySet).toHaveBeenCalledWith({ enabled: true, url: "wss://relay.example.org", pin: null, token }),
    );
    expect((await screen.findByTestId("relay-state")).textContent).toContain("Verbunden");
  });

  it("gespeichertes Token kommt nie zurück; leer lassen behält es", async () => {
    vi.mocked(api.relayGet).mockResolvedValue({
      enabled: true,
      url: "wss://relay.example.org/v1/tunnel",
      pin: null,
      hasToken: true,
      tokenStored: true,
    });
    render(RelaySettings);
    const input = (await screen.findByTestId("relay-token")) as HTMLInputElement;
    expect(input.value).toBe("");
    expect(input.type).toBe("password");
    expect(input.placeholder).toContain("gespeichert");
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() => expect(api.relaySet).toHaveBeenCalledWith(expect.objectContaining({ token: null })));
    // Andere Adresse: altes Token gilt nicht.
    vi.mocked(api.relaySet).mockClear();
    await fireEvent.input(screen.getByTestId("relay-url"), { target: { value: "wss://anders.example.org" } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Relay-Token");
    expect(api.relaySet).not.toHaveBeenCalled();
    vi.mocked(api.relayGet).mockReset();
    vi.mocked(api.relayGet).mockResolvedValue({ enabled: false, url: "", pin: null, hasToken: false, tokenStored: false });
  });

  it("Laden scheitert: Formular bleibt bedienbar und zeigt den Fehler", async () => {
    vi.mocked(api.relayGet).mockRejectedValueOnce("Gesperrt");
    render(RelaySettings);
    const url = (await screen.findByTestId("relay-url")) as HTMLInputElement;
    expect(url.disabled).toBe(false);
    expect(url.type).toBe("text");
    expect((await screen.findByRole("alert")).textContent).toContain("Gesperrt");
  });

  it("Adresse ohne Schema und lokaler ws-Relay gehen unverändert an den Kern", async () => {
    render(RelaySettings);
    const token = crypto.randomUUID() + crypto.randomUUID();
    await fireEvent.click(await screen.findByTestId("relay-enabled"));
    await fireEvent.input(screen.getByTestId("relay-url"), { target: { value: "ws://127.0.0.1:8080" } });
    await fireEvent.input(screen.getByTestId("relay-token"), { target: { value: token } });
    await fireEvent.click(screen.getByRole("button", { name: "Speichern" }));
    await waitFor(() =>
      expect(api.relaySet).toHaveBeenCalledWith(expect.objectContaining({ url: "ws://127.0.0.1:8080" })),
    );
  });

  it("getrennt zeigt den Grund und dass nicht direkt verbunden wird", async () => {
    vi.mocked(api.relayStatus).mockResolvedValueOnce({
      state: "disconnected",
      error: "Der Relay hat das Token abgelehnt.",
      since: 1,
    });
    render(RelaySettings);
    const s = await screen.findByTestId("relay-state");
    expect((s).textContent).toContain("keine Verbindungen");
    expect((s).textContent).toContain("Token abgelehnt");
  });
});
