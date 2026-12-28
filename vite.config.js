import adapter from "@sveltejs/adapter-static";
import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";
import { sveltekit } from "@sveltejs/kit/vite";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [
    // SvelteKit 3 takes its options here; it no longer reads a `svelte.config.js`.
    sveltekit({
      preprocess: vitePreprocess(),
      // Tauri has no Node.js server for SSR, so the static adapter writes `index.html` as the fallback page, which
      // puts the app in SPA mode. See https://svelte.dev/docs/kit/single-page-apps and
      // https://v2.tauri.app/start/frontend/sveltekit/
      adapter: adapter({ fallback: "index.html" }),
      // SvelteKit 3 asks for `_app/version.json` every hour to notice a new deployment. A packaged app has none while
      // it runs, so the timer is off. The same request on window focus cannot be switched off; the app's
      // `connect-src` policy refuses it, and SvelteKit treats that as "no new version".
      version: { pollInterval: 0 },
    }),
  ],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
