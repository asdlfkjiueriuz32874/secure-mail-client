// #142: Nach angewendeter Konfiguration vom Relay ist der Relay festgelegt:
// Schalter ausgegraut, Adresse schreibgeschützt, Hinweis; Token bleibt änderbar.
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let locked: boolean | undefined = true;

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    relayGet: vi.fn(async () => ({
      enabled: true,
      url: "wss://relay.example.org/v1/tunnel",
      pin: null,
      hasToken: true,
      tokenStored: true,
      locked,
    })),
    relayStatus: vi.fn(async () => ({ state: "connected", error: null, since: 0 })),
    onRelayStatus: vi.fn(async () => () => {}),
    relayWipeLog: vi.fn(async () => []),
  };
});

import RelaySettings from "./RelaySettings.svelte";

beforeEach(() => {
  locked = true;
});
afterEach(cleanup);

describe("Relay festgelegt (#142)", () => {
  it("Schalter aus, Adresse schreibgeschützt, Hinweis sichtbar, Token änderbar", async () => {
    render(RelaySettings);
    const schalter = (await screen.findByTestId("relay-enabled")) as HTMLInputElement;
    expect(schalter.checked).toBe(true);
    expect(schalter.disabled).toBe(true);
    expect(schalter.getAttribute("aria-describedby")).toBe("relay-festgelegt");
    expect((screen.getByTestId("relay-url") as HTMLInputElement).readOnly).toBe(true);
    expect(screen.getByTestId("relay-festgelegt").textContent).toContain("nicht ausschalten");
    expect((screen.getByTestId("relay-token") as HTMLInputElement).readOnly).toBe(false);
  });

  it("nicht festgelegt (auch ältere Kerne ohne Feld): frei bedienbar", async () => {
    for (const l of [false, undefined]) {
      locked = l;
      render(RelaySettings);
      const schalter = (await screen.findByTestId("relay-enabled")) as HTMLInputElement;
      expect(schalter.disabled).toBe(false);
      expect((screen.getByTestId("relay-url") as HTMLInputElement).readOnly).toBe(false);
      expect(screen.queryByTestId("relay-festgelegt")).toBeNull();
      cleanup();
    }
  });
});
