// Texte zum Zustand der Aktualisierung (Feature 28).
import type { UpdateState } from "./api";

export function updateText(s: UpdateState): string {
  switch (s.state) {
    case "unsupported":
      return "Diese Installation sucht nicht nach Updates (Entwicklungsversion oder ohne passendes Release-Paket).";
    case "off":
      return "Die Suche beim Start ist ausgeschaltet.";
    case "checking":
      return "Suche nach Updates …";
    case "current":
      return "Die App ist auf dem neuesten Stand.";
    case "downloading":
      return `Version ${s.version} wird geladen …`;
    case "ready":
      return `Version ${s.version} ist geladen und geprüft. Sie wird beim nächsten Start installiert.`;
    case "manual":
      return `Version ${s.version} ist geladen und geprüft. Das Debian-Paket braucht zum Installieren Administratorrechte.`;
    case "failed":
      return `Version ${s.version} ließ sich nicht installieren: ${s.reason}. Bitte von Hand von GitHub installieren.`;
    case "error":
      return `Keine Update-Prüfung möglich: ${s.reason}`;
    default:
      return "";
  }
}

/** Kurzer Hinweis (Toast), sobald ein Update bereitliegt. */
export function updateNotice(s: UpdateState): string | null {
  if (s.state === "ready") return `Update auf Version ${s.version} ist bereit und wird beim nächsten Start installiert.`;
  if (s.state === "manual") return `Update auf Version ${s.version} ist geladen. Installieren unter Einstellungen → Sicherheit.`;
  if (s.state === "failed") return `Update auf Version ${s.version} ließ sich nicht installieren. Details unter Einstellungen → Sicherheit.`;
  return null;
}
