import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

// Two pages: the editor and the Play Mode window (Req 48).
export default defineConfig({
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: {
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("./index.html", import.meta.url)),
        play: fileURLToPath(new URL("./play.html", import.meta.url)),
      },
    },
  },
});
