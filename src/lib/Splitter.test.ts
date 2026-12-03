// Zieh-Griff: Min/Max, Tastatur, Doppelklick, ARIA-Wert.
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import Splitter from "./Splitter.svelte";

afterEach(cleanup);

function setup(value = 340) {
  const onchange = vi.fn();
  render(Splitter, { value, min: 280, max: 600, defaultValue: 340, onchange });
  return { onchange, el: screen.getByRole("separator") };
}

describe("Splitter", () => {
  it("ist fokussierbar und meldet Wert und Grenzen", () => {
    const { el } = setup(420);
    expect(el.getAttribute("tabindex")).toBe("0");
    expect(el.getAttribute("aria-valuenow")).toBe("420");
    expect(el.getAttribute("aria-valuemin")).toBe("280");
    expect(el.getAttribute("aria-valuemax")).toBe("600");
    expect(el.getAttribute("aria-orientation")).toBe("vertical");
  });

  it("Pfeiltasten ändern die Breite innerhalb der Grenzen", async () => {
    const { el, onchange } = setup(340);
    await fireEvent.keyDown(el, { key: "ArrowRight" });
    expect(onchange).toHaveBeenLastCalledWith(356, true);
    await fireEvent.keyDown(el, { key: "ArrowLeft", shiftKey: true });
    expect(onchange).toHaveBeenLastCalledWith(280, true);
    await fireEvent.keyDown(el, { key: "End" });
    expect(onchange).toHaveBeenLastCalledWith(600, true);
    await fireEvent.keyDown(el, { key: "Home" });
    expect(onchange).toHaveBeenLastCalledWith(280, true);
  });

  it("nicht über das Maximum hinaus", async () => {
    const { el, onchange } = setup(596);
    await fireEvent.keyDown(el, { key: "ArrowRight", shiftKey: true });
    expect(onchange).toHaveBeenLastCalledWith(600, true);
  });

  it("Doppelklick und Eingabe setzen die Standardbreite", async () => {
    const { el, onchange } = setup(500);
    await fireEvent.dblClick(el);
    expect(onchange).toHaveBeenLastCalledWith(340, true);
    await fireEvent.keyDown(el, { key: "Enter" });
    expect(onchange).toHaveBeenLastCalledWith(340, true);
  });

  it("Ziehen wird begrenzt und am Ende gespeichert", async () => {
    const { el, onchange } = setup(340);
    await fireEvent.pointerDown(el, { button: 0, clientX: 100, pointerId: 1 });
    await fireEvent.pointerUp(el, { clientX: 2000, pointerId: 1 });
    expect(onchange).toHaveBeenLastCalledWith(600, true);
    await fireEvent.pointerDown(el, { button: 0, clientX: 500, pointerId: 1 });
    await fireEvent.pointerUp(el, { clientX: 0, pointerId: 1 });
    expect(onchange).toHaveBeenLastCalledWith(280, true);
  });
});
