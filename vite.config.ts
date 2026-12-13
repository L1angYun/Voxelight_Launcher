import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { fileURLToPath, URL } from "node:url";

// The development server must not hand out local build settings (they can hold
// keys) or build output. Vite's own list has to be repeated: this replaces it.
const privateFiles = [
  ".env", ".env.*", "*.{crt,pem,key,p12,pfx,cer,der}", ".npmrc", ".yarnrc.yml", "**/.git/**",
  "**/.cargo/**", "**/src-tauri/target/**",
];

export default defineConfig(({ mode }) => {
  const srcAlias = fileURLToPath(new URL("./src", import.meta.url));
  if (mode === "setup") {
    return {
      root: fileURLToPath(new URL("./setup", import.meta.url)),
      publicDir: fileURLToPath(new URL("./public", import.meta.url)),
      plugins: [react(), tailwindcss()],
      resolve: { alias: { "@": srcAlias } },
      clearScreen: false,
      server: {
        port: 1421,
        strictPort: true,
        fs: { deny: privateFiles },
        watch: {
          ignored: [
            "**/src-tauri/**",
            "**/bin/**",
            "**/obj/**",
            "**/.vs/**",
            "**/releases/**",
            "**/_backup/**",
          ],
        },
      },
      build: {
        outDir: fileURLToPath(new URL("./dist/setup", import.meta.url)),
        emptyOutDir: true,
        target: "es2022",
      },
    };
  }
  return {
    plugins: [react(), tailwindcss()],
    resolve: { alias: { "@": srcAlias } },
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
      fs: { deny: privateFiles },
      // Rust and installer outputs contain HTML/DLLs. Watching them can restart
      // the UI during compilation and hit files locked by the Windows linker.
      watch: {
        ignored: [
          "**/src-tauri/**",
          "**/bin/**",
          "**/obj/**",
          "**/.vs/**",
          "**/releases/**",
          "**/_backup/**",
        ],
      },
    },
    build: {
      target: "es2022",
      rolldownOptions: {
        output: {
          codeSplitting: {
            groups: [
              {
                name: "skin-renderer",
                test: /node_modules[\\/](three|skinview3d|skinview-utils)[\\/]/,
              },
              {
                name: "motion",
                test: /node_modules[\\/](motion|motion-dom|motion-utils|framer-motion)[\\/]/,
              },
            ],
          },
        },
      },
    },
  };
});
