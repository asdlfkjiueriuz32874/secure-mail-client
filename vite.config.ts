import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Einstellungen für Tauri: fester Port, Rust-Verzeichnis nicht beobachten.
export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "localhost",
    watch: { ignored: ["**/src-tauri/**", "**/crates/**", "**/target/**"] },
  },
  build: {
    target: "es2022",
    sourcemap: false,
  },
});
