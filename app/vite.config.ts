import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";

const api = fileURLToPath(new URL("../crates/au-service/api.ts", import.meta.url));

// Tauri erwartet einen festen Port; im Browser-Modus egal.
export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  resolve: { alias: { $api: api } },
  server: { port: 5173, strictPort: true, host: "127.0.0.1" },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true, chunkSizeWarningLimit: 800 },
  test: { include: ["src/**/*.test.ts"], environment: "node" },
});
