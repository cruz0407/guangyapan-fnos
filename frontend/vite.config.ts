import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
export default defineConfig(({ command }) => ({
  plugins: [react()],
  base: command === "build" ? "/ui-v2/" : "/",
  publicDir: false,
  build: {
    manifest: true,
    assetsInlineLimit: 0,
    rollupOptions: {
      output: {
        entryFileNames: "assets/[name]-[hash].min.js",
        chunkFileNames: "assets/[name]-[hash].min.js",
      },
    },
  },
  server: {
    host: "127.0.0.1",
    proxy: {
      "^/(api/|brand_guangya_txt.svg|favicon.ico|icon.png|qrcode.min.js|empty.png|brand_logo_text.png|icon-256.png)":
        "http://127.0.0.1:18998",
    },
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    restoreMocks: true,
    unstubGlobals: true,
  },
}));
