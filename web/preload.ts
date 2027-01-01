import type { Plugin } from "vite";

// A dynamic importer already evaluated its static graph. Keep only new
// dependencies in Vite's preload lists, leaving CSS and HTML entries alone.
export function preload() {
  const imports = new Map<string, string[]>();
  return {
    name: "skip-loaded-preloads",
    apply: "build",
    generateBundle: {
      order: "pre",
      handler(_, bundle) {
        imports.clear();
        for (const item of Object.values(bundle)) {
          if (item.type === "chunk") imports.set(item.fileName, item.imports);
        }
      },
    },
    config() {
      return {
        build: {
          modulePreload: {
            resolveDependencies(_, deps, host) {
              if (host.hostType !== "js") return deps;
              const loaded = new Set([host.hostId]);
              for (const file of loaded) {
                for (const dep of imports.get(file) ?? []) loaded.add(dep);
              }
              return deps.filter((dep) => !loaded.has(dep));
            },
          },
        },
      };
    },
  } satisfies Plugin;
}
