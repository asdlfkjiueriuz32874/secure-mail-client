// Dezente Bestätigungen („Kontakt gespeichert“). Nur im Arbeitsspeicher;
// Texte enthalten keine Mailinhalte.

export interface Toast {
  id: number;
  text: string;
}

export const toasts = $state<Toast[]>([]);
let next = 1;

/** Zeigt eine Meldung für `ms` Millisekunden. */
export function showToast(text: string, ms = 4000): void {
  const id = next++;
  toasts.push({ id, text });
  setTimeout(() => dismissToast(id), ms);
}

export function dismissToast(id: number): void {
  const i = toasts.findIndex((t) => t.id === id);
  if (i >= 0) toasts.splice(i, 1);
}
