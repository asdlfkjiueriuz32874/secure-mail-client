import { describe, expect, it } from "vitest";
import { epoch, fromInputs, isoDate, monthGrid, onDay, rangeTitle, startOfWeek, whenLabel } from "./caldates";

describe("Kalenderrechnung", () => {
  it("Monatsraster beginnt am Montag und hat 6 Wochen", () => {
    const g = monthGrid(new Date(2026, 11, 15));
    expect(g).toHaveLength(42);
    expect(isoDate(g[0]!)).toBe("2026-11-30");
    expect(g[0]!.getDay()).toBe(1);
    expect(isoDate(startOfWeek(new Date(2026, 11, 6)))).toBe("2026-11-30");
  });

  it("Formularwerte in Ortszeit, ungültige Eingaben ergeben NaN", () => {
    expect(fromInputs("2026-12-04", "10:30")).toBe(epoch(new Date(2026, 11, 4, 10, 30)));
    expect(fromInputs("04.12.2026", "10:30")).toBeNaN();
    expect(fromInputs("2026-12-04", "")).toBeNaN();
  });

  it("Termine am Tag, Ende exklusiv", () => {
    const d = new Date(2026, 11, 4);
    const mitternacht = epoch(new Date(2026, 11, 5));
    expect(onDay({ start: mitternacht - 3600, end: mitternacht }, d)).toBe(true);
    expect(onDay({ start: mitternacht, end: mitternacht + 3600 }, d)).toBe(false);
    // Ohne Dauer zählt der Beginn.
    expect(onDay({ start: mitternacht - 60, end: mitternacht - 60 }, d)).toBe(true);
  });

  it("Titel und Zeitangaben", () => {
    expect(rangeTitle("month", new Date(2026, 11, 4))).toBe("Dezember 2026");
    expect(rangeTitle("week", new Date(2026, 11, 4))).toBe("30. Nov. – 6. Dez. 2026");
    expect(
      whenLabel({ allDay: true, start: 0, end: 0, startDate: "2026-12-24", endDate: "2026-12-27" }),
    ).toBe("Do, 24. Dezember 2026 – Sa, 26. Dezember 2026, ganztägig");
    const s = epoch(new Date(2026, 11, 4, 9, 0));
    expect(whenLabel({ allDay: false, start: s, end: s + 5400, startDate: null, endDate: null })).toBe(
      "Fr, 4. Dezember 2026, 09:00–10:30",
    );
  });
});
