import { createHash } from "node:crypto";
import type { Plugin } from "vite";

const shared = "\0tyller-shared-icon?";

// Mermaid's C4 and sequence diagrams each carry the same 13 KB database icon.
// Move such a path to one module, named after its text, so another path stays
// separate.
export function sharedMermaidIconPlugin() {
  const paths = new Map<string, string>();
  return {
    name: "share-mermaid-icon",
    apply: "build",
    enforce: "pre",
    resolveId(this: void, id) {
      return id.startsWith(shared) ? id : undefined;
    },
    load(this: void, id) {
      return paths.get(id);
    },
    transform(this: void, code, id) {
      if (!/\/mermaid\/dist\/chunks\/mermaid\.core\/[\w-]+\.mjs$/.test(id))
        return;
      const path = /"M[\d\s.,a-zA-Z-]{10000,}"/.exec(code)?.[0];
      if (!path) return;
      const key =
        shared + createHash("sha256").update(path).digest("hex").slice(0, 16);
      paths.set(key, `export default ${path};`);
      return {
        code: `import icon$path from ${JSON.stringify(key)};\n${code.replace(path, () => "icon$path")}`,
        map: null,
      };
    },
  } satisfies Plugin;
}
