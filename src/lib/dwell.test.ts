import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DwellTimer } from "./dwell";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("Verweildauer", () => {
  it("löst nach der vollen Zeit aus, einmal", () => {
    const fire = vi.fn();
    const t = new DwellTimer(3000, fire);
    t.start();
    vi.advanceTimersByTime(2999);
    expect(fire).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(fire).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(10_000);
    expect(fire).toHaveBeenCalledTimes(1);
  });

  it("Abbruch und Neustart setzen zurück", () => {
    const fire = vi.fn();
    const t = new DwellTimer(3000, fire);
    t.start();
    vi.advanceTimersByTime(2000);
    t.cancel();
    vi.advanceTimersByTime(5000);
    expect(fire).not.toHaveBeenCalled();
    t.start();
    vi.advanceTimersByTime(2000);
    t.start(); // andere Nachricht: wieder volle Zeit
    vi.advanceTimersByTime(2999);
    expect(fire).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(fire).toHaveBeenCalledOnce();
  });

  it("pausiert ohne Fokus und behält die Restzeit", () => {
    const fire = vi.fn();
    const t = new DwellTimer(3000, fire);
    t.start();
    vi.advanceTimersByTime(1000);
    t.pause();
    vi.advanceTimersByTime(60_000);
    expect(fire).not.toHaveBeenCalled();
    t.resume();
    vi.advanceTimersByTime(1999);
    expect(fire).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(fire).toHaveBeenCalledOnce();
  });

  it("ohne Fokus gestartet: läuft erst nach resume", () => {
    const fire = vi.fn();
    const t = new DwellTimer(3000, fire);
    t.start(false);
    vi.advanceTimersByTime(10_000);
    expect(fire).not.toHaveBeenCalled();
    expect(t.running).toBe(false);
    t.resume();
    vi.advanceTimersByTime(3000);
    expect(fire).toHaveBeenCalledOnce();
  });
});
