import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { applyTheme, resolveTheme, systemPrefersDark } from "./lib/theme";

// Vor dem ersten Zeichnen: Plattform (Abstand zu den macOS-Fensterknöpfen)
// und Erscheinungsbild nach System, bis die gespeicherte Wahl geladen ist.
if (/Mac/i.test(navigator.userAgent)) document.documentElement.classList.add("macos");
applyTheme(resolveTheme("system", systemPrefersDark()));

const target = document.getElementById("app");
if (!target) throw new Error("Element #app fehlt");

export default mount(App, { target });
