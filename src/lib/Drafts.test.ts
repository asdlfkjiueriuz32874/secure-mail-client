// Entwurfsliste: Öffnen übergibt den gespeicherten Entwurf, Löschen nur nach Bestätigung.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", async (orig) => {
  const real = await orig<typeof import("./api")>();
  return {
    ...real,
    listDrafts: vi.fn(async () => [{ id: 3, to: "bob@example.org", subject: "Angebot", protected: true, updated: 1_796_300_000 }]),
    openDraft: vi.fn(async () => ({
      id: 3, to: "bob@example.org", cc: "", bcc: "", subject: "Angebot", body: "x",
      encrypt: true, sign: true, replyTo: 9, protected: true, updated: 1_796_300_000,
    })),
    deleteDraft: vi.fn(async () => {}),
  };
});

import * as api from "./api";
import Drafts from "./Drafts.svelte";

afterEach(cleanup);

describe("Drafts", () => {
  it("öffnet und löscht nach Bestätigung", async () => {
    const onOpen = vi.fn();
    render(Drafts, { accountId: "a", onOpen });
    await screen.findByText("Angebot");
    expect(screen.getByText("Antwort auf verschlüsselte Nachricht")).toBeTruthy();
    await fireEvent.click(screen.getByText("Angebot"));
    await waitFor(() => expect(onOpen).toHaveBeenCalled());
    expect(onOpen.mock.calls[0]![0]).toMatchObject({ id: 3, protected: true });

    await fireEvent.click(screen.getByText("Löschen"));
    expect(api.deleteDraft).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByText("Wirklich löschen"));
    await waitFor(() => expect(api.deleteDraft).toHaveBeenCalledWith("a", 3));
  });
});
