import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port; fail instead of drifting
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    // cargo writes into src-tauri/target during dev; watching it crashes
    // the Vite file watcher with EBUSY on locked .exe files
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "chrome105",
  },
});
