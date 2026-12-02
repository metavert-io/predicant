/// <reference types="vitest/config" />
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// The dev server only ever listens on localhost.
const port = Number(process.env.PREDICANT_WEB_PORT ?? 4880);

export default defineConfig({
  // Relative asset paths so the build works from any folder or an IPFS gateway path.
  base: "./",
  plugins: [react(), tailwindcss()],
  define: { global: "globalThis" },
  // fs.allow: the white paper page imports ../docs/WHITEPAPER.md at build time (?raw).
  server: { host: "127.0.0.1", port, strictPort: true, fs: { allow: [".", "../docs"] } },
  preview: { host: "127.0.0.1", port, strictPort: true },
  build: { chunkSizeWarningLimit: 2000 },
  test: { include: ["src/**/*.test.ts", "tools/agent/**/*.test.ts"], environment: "node", testTimeout: 60_000 },
});
