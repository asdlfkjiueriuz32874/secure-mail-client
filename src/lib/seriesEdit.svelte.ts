// Serientermine bearbeiten und anlegen (Feature 36), gemeinsam für
// Kalender und Einstellungen. Wert liegt im Tresor; Standard aus
// (AGENTS.md Abschn. 8: wiederkehrende Termine vorerst nur lesbar).
import * as api from "./api";

export const seriesEdit = $state({ on: false });

export async function loadSeriesEdit(): Promise<void> {
  try {
    seriesEdit.on = (await api.seriesEditGet()) === true;
  } catch {
    // gesperrt oder nicht verfügbar: aus
    seriesEdit.on = false;
  }
}

export async function setSeriesEdit(on: boolean): Promise<void> {
  seriesEdit.on = (await api.seriesEditSet(on)) === true;
}
