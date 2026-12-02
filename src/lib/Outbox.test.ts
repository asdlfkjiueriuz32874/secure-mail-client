// Unklarer Versand darf nur nach ausdrücklicher Bestätigung erneut gesendet werden.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listOutbox: vi.fn(async () => [
      { id: 7, subject: "Angebot", recipients: 2, status: "unclear", sentCopy: false, error: "Versandstatus unklar: …", created: 1_796_200_000 },
    ]),
    resendOutbox: vi.fn(async () => {}),
    discardOutbox: vi.fn(async () => {}),
    onOutbox: vi.fn(async () => () => {}),
  };
});

import * as api from "./api";
import Outbox from "./Outbox.svelte";

afterEach(cleanup);

describe("Outbox", () => {
  it("fragt vor erneutem Senden nach und warnt vor Doppelzustellung", async () => {
    render(Outbox, { accountId: "a" });
    await screen.findByText("Versandstatus unklar");
    await fireEvent.click(screen.getByText("Erneut senden …"));
    expect(api.resendOutbox).not.toHaveBeenCalled();
    expect(screen.getByText(/doppelten Zustellung/)).toBeTruthy();
    await fireEvent.click(screen.getByText("Trotzdem erneut senden"));
    expect(api.resendOutbox).toHaveBeenCalledWith("a", 7);
  });
});
