// Ziehen von Nachrichten auf einen Ordner der Seitenleiste.
//
// Bewusst mit Pointer-Ereignissen statt HTML5-Drag-&-Drop: Tauri fängt
// Drag & Drop im Fenster nativ ab (Datei-Drops für Anhänge und
// Schlüsselimport). Dann kommen `dragover`/`drop` im Webview nicht an.
//
// Ziele sind Elemente mit `data-drop-folder` (Ordner-ID) und
// `data-drop-account`; die Seitenleiste setzt sie nur an erlaubten Ordnern.

/** Ab dieser Bewegung (px) gilt ein Druck als Ziehen, darunter als Klick. */
export const DRAG_THRESHOLD = 5;

export const msgDrag = $state({
  /** Ziehen läuft (Schwelle überschritten). */
  active: false,
  /** Gezogene Nachrichten (lokale IDs). */
  ids: [] as number[],
  /** Kurzer Text am Zeiger. */
  label: "",
  x: 0,
  y: 0,
  /** Ordner unter dem Zeiger, falls erlaubt. */
  over: null as { accountId: string; folderId: number } | null,
});

/** Erlaubtes Ziel an der Zeigerposition. */
export function dropTargetAt(x: number, y: number): { accountId: string; folderId: number } | null {
  const hit = typeof document.elementFromPoint === "function" ? document.elementFromPoint(x, y) : null;
  const el = hit?.closest<HTMLElement>("[data-drop-folder]");
  const folderId = Number(el?.dataset.dropFolder);
  const accountId = el?.dataset.dropAccount;
  if (!el || !accountId || !Number.isInteger(folderId) || folderId <= 0) return null;
  return { accountId, folderId };
}

export function resetDrag() {
  msgDrag.active = false;
  msgDrag.ids = [];
  msgDrag.label = "";
  msgDrag.over = null;
}
