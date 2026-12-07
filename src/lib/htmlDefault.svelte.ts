// HTML-Fassung standardmäßig anzeigen (Feature 31, Änderungsantrag #123).
// Wert liegt im Tresor; ohne Antwort gilt „aus“ (Standard reiner Text).
import * as api from "./api";

export const htmlDefault = $state({ on: false });

export async function loadHtmlDefault(): Promise<void> {
  try {
    htmlDefault.on = (await api.htmlDefaultGet()) === true;
  } catch {
    htmlDefault.on = false;
  }
}

export async function setHtmlDefault(on: boolean): Promise<void> {
  htmlDefault.on = await api.htmlDefaultSet(on);
}
