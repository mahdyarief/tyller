import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import solid from "@solidjs/vite-plugin";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vitest/config";
import { editorLanguageCatalogPlugin } from "./editorLanguageCatalogPlugin.ts";
import { fileIconAssetsPlugin } from "./fileIconAssetsPlugin.ts";
import { htmlEntitiesPlugin } from "./htmlEntitiesPlugin.ts";
import { iconPathsPlugin } from "./iconPathsPlugin.ts";
import { preload } from "./preload.ts";
import { sharedChevrotainPlugin } from "./sharedChevrotainPlugin.ts";
import { sharedJisonPlugin } from "./sharedJisonPlugin.ts";
import { sharedMermaidIconPlugin } from "./sharedMermaidIconPlugin.ts";
import { smallUnderscorePlugin } from "./smallUnderscorePlugin.ts";

const root = import.meta.dirname;
const bench = process.env.TYLLER_BENCH === "1";
if (bench) {
  const config = JSON.parse(
    readFileSync(resolve(root, "../src-tauri/tauri.conf.json"), "utf8"),
  );
  const identifier = process.env.TYLLER_BENCH_IDENTIFIER;
  if (!identifier || identifier === config.identifier) {
    throw new Error(
      "TYLLER_BENCH=1 needs its own TYLLER_BENCH_IDENTIFIER. Run scripts/app-lab/run.py.",
    );
  }
}

export default defineConfig(async () => ({
  root,
  plugins: [
    {
      name: "unused-dependencies",
      enforce: "pre",
      resolveId(id: string, importer?: string) {
        // The frontmatter export shares a barrel with two eager, unused renderers.
        if (
          importer?.endsWith("/markmap-lib/dist/plugins.mjs") &&
          (id === "highlight.js" || id === "@vscode/markdown-it-katex")
        ) {
          return "\0unused-dependency";
        }
        // Mammoth needs it only to write .docx files, which the app never does.
        if (
          id === "xmlbuilder" &&
          importer?.endsWith("/mammoth/lib/xml/writer.js")
        )
          return "\0unused-dependency";
      },
      load(id: string) {
        if (id === "\0unused-dependency") return "export default {};";
      },
    },
    htmlEntitiesPlugin(),
    iconPathsPlugin(),
    preload(),
    sharedChevrotainPlugin(),
    sharedJisonPlugin(),
    sharedMermaidIconPlugin(),
    smallUnderscorePlugin(),
    editorLanguageCatalogPlugin(),
    fileIconAssetsPlugin(),
    solid(),
    tailwindcss(),
    ...(process.env.INSPECT === "true"
      ? [(await import("vite-plugin-inspect")).default()]
      : []),
    ...(process.env.ANALYZE === "true"
      ? [
          (await import("rollup-plugin-visualizer")).visualizer({
            filename: "stats.html",
            gzipSize: true,
            brotliSize: true,
          }),
        ]
      : []),
  ],
  define: { __TYLLER_BENCH__: JSON.stringify(bench) },
  publicDir: resolve(root, "../public"),
  resolve: {
    alias: {
      "@": resolve(root, "src"),
      "vscode-languageserver-protocol": resolve(
        root,
        "src/features/lsp/lib/protocolShim.ts",
      ),
    },
  },
  clearScreen: false,
  server: {
    headers: { "Content-Security-Policy": "frame-ancestors 'none'" },
    port: 1420,
    strictPort: true,
    host: "127.0.0.1",
    hmr: { protocol: "ws", host: "127.0.0.1", port: 1421 },
  },
  build: {
    target:
      process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome120" : "es2022",
    outDir: resolve(root, "../dist"),
    emptyOutDir: true,
    rolldownOptions: {
      input: {
        main: resolve(root, "index.html"),
        settings: resolve(root, "settings.html"),
        "web-index": resolve(root, "web-index.html"),
        "remote-relay": resolve(root, "remote-relay.html"),
        "remote-runtime": resolve(root, "src/web/runtime/main.ts"),
      },
      output: {
        // Keep the lazy preview stack (mermaid/katex subgraphs) out of
        // shared/manual chunks so they never merge into a startup chunk:
        // rolldown's default splitting already keeps dynamic-import
        // subgraphs separate; this guard documents the invariant the
        // size budgets rely on. No manualChunks groups are added.
        entryFileNames(chunk: { name?: string }) {
          return chunk.name === "remote-runtime"
            ? "remote-runtime.js"
            : "assets/[name]-[hash].js";
        },
        chunkFileNames(chunk: { name: string; moduleIds: readonly string[] }) {
          // Avoid repeating vendor hashes and long icon names in every import.
          if (/-[A-Z0-9]{8}$/.test(chunk.name)) return "assets/vendor-[hash].js";
          if (chunk.name.endsWith("Icon")) return "assets/icon-[hash].js";
          return chunk.moduleIds.some((id) =>
            id.endsWith("/ghostty/ghosttySession.ts"),
          )
            ? "assets/ghosttySession-[hash].js"
            : "assets/[name]-[hash].js";
        },
      },
      treeshake: {
        manualPureFunctions: ["console.debug", "console.info", "console.trace"],
      },
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: [resolve(root, "src/vitest.setup.ts")],
    // Above the async wait set there, so a missing element names itself.
    testTimeout: 40_000,
  },
}));
