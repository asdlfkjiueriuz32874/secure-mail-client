// Erscheinungsbild: manuelle Wahl vor Systemerkennung; „System“ folgt live.
import { afterEach, describe, expect, it } from "vitest";
import { applyTheme, followTheme, resolveTheme, type ThemePref } from "./theme";

function fakeMedia(dark: boolean) {
  const listeners = new Set<() => void>();
  const mq = {
    matches: dark,
    addEventListener: (_: string, f: () => void) => listeners.add(f),
    removeEventListener: (_: string, f: () => void) => listeners.delete(f),
    set(d: boolean) {
      this.matches = d;
      listeners.forEach((f) => f());
    },
    listeners,
  };
  return mq;
}

afterEach(() => {
  delete document.documentElement.dataset.theme;
});

describe("Erscheinungsbild", () => {
  it("manuelle Wahl hat Vorrang vor der Systemerkennung", () => {
    expect(resolveTheme("light", true)).toBe("light");
    expect(resolveTheme("dark", false)).toBe("dark");
    expect(resolveTheme("system", true)).toBe("dark");
    expect(resolveTheme("system", false)).toBe("light");
  });

  it("setzt data-theme am Wurzelelement", () => {
    applyTheme("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
    applyTheme("light");
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("„System“ folgt einem Wechsel des Systems ohne Neustart", () => {
    const mq = fakeMedia(false);
    let pref: ThemePref = "system";
    const stop = followTheme(() => pref, mq as unknown as MediaQueryList);
    expect(document.documentElement.dataset.theme).toBe("light");
    mq.set(true);
    expect(document.documentElement.dataset.theme).toBe("dark");
    mq.set(false);
    expect(document.documentElement.dataset.theme).toBe("light");
    stop();
    expect(mq.listeners.size).toBe(0);
  });

  it("manuelle Wahl bleibt bei Systemwechsel unverändert", () => {
    const mq = fakeMedia(false);
    let pref: ThemePref = "dark";
    followTheme(() => pref, mq as unknown as MediaQueryList);
    expect(document.documentElement.dataset.theme).toBe("dark");
    mq.set(false);
    mq.set(true);
    mq.set(false);
    expect(document.documentElement.dataset.theme).toBe("dark");
    pref = "light";
    applyTheme(resolveTheme(pref, mq.matches));
    mq.set(true);
    expect(document.documentElement.dataset.theme).toBe("light");
  });
});
