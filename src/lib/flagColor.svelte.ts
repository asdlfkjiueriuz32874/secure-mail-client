// Schriftfarbe markierter Nachrichten in der Nachrichtenliste (#169). Der
// Wert liegt im Tresor; angewendet wird er als `data-flag-color` am
// <html>-Element (Farben als Tokens in app.css, hell und dunkel ≥ 4,5:1).
import * as api from "./api";

export const FLAG_COLORS: readonly { value: api.FlagColor; label: string }[] = [
  { value: "red", label: "Rot" },
  { value: "orange", label: "Orange" },
  { value: "green", label: "Grün" },
  { value: "blue", label: "Blau" },
  { value: "purple", label: "Lila" },
  { value: "none", label: "Keine (normale Schrift)" },
];

export const flagColor = $state<{ value: api.FlagColor }>({ value: "red" });

function apply(v: api.FlagColor) {
  flagColor.value = v;
  if (typeof document !== "undefined") document.documentElement.dataset.flagColor = v;
}

export async function loadFlagColor(): Promise<void> {
  try {
    const v = await api.flagColorGet();
    apply(FLAG_COLORS.some((c) => c.value === v) ? v : "red");
  } catch {
    apply("red");
  }
}

export async function setFlagColor(v: api.FlagColor): Promise<void> {
  apply(await api.flagColorSet(v));
}
