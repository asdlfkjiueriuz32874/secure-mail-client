// Verweildauer bis „gelesen“ (Sekunden), gemeinsam für Mailbox und
// Einstellungen. Wert liegt im Tresor; ohne Antwort gilt der Standard.
import * as api from "./api";
import { READ_AFTER_MS } from "./dwell";

export const readAfter = $state({ seconds: READ_AFTER_MS / 1000 });

export async function loadReadAfter(): Promise<void> {
  try {
    const s = await api.readAfterGet();
    if ((api.READ_AFTER_CHOICES as readonly number[]).includes(s)) readAfter.seconds = s;
  } catch {
    // gesperrt oder nicht verfügbar: Standard bleibt
  }
}

export async function setReadAfter(seconds: number): Promise<void> {
  readAfter.seconds = await api.readAfterSet(seconds);
}
