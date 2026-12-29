import { globSync, readFileSync } from "node:fs";
import { dirname } from "node:path";
import type { Plugin } from "vite";

const shared = "\0tyller-shared-chevrotain?";
const names = ["EOF", "Lexer", "Parser", "createToken", "tokenMatcher"];

function bundledVersion(code: string) {
  const version = /\/chevrotain@([\d.]+)\//.exec(code)?.[1];
  const complete = names.every((name) =>
    new RegExp(`^(?:var|function) ${name}\\b`, "m").test(code),
  );
  return complete ? version : undefined;
}

// Mermaid's parser package bundles Chevrotain, and the use case diagram imports
// the same version again. Give the diagram the bundled copy. Other versions
// stay separate.
export function sharedChevrotainPlugin() {
  return {
    name: "share-chevrotain",
    apply: "build",
    enforce: "pre",
    async resolveId(id, importer) {
      if (id !== "chevrotain" || !importer?.includes("/usecaseDiagram-"))
        return;
      const own = await this.resolve(id, importer, { skipSelf: true });
      const parser = await this.resolve("@mermaid-js/parser", importer);
      const version = own && /\/chevrotain@([\d.]+)\//.exec(own.id)?.[1];
      if (!version || !parser) return own;
      const chunk = globSync(
        `${dirname(parser.id)}/chunks/mermaid-parser.core/chunk-*.mjs`,
      ).find((file) => bundledVersion(readFileSync(file, "utf8")) === version);
      return chunk ? shared + chunk : own;
    },
    load(this: void, id) {
      if (!id.startsWith(shared)) return;
      const chunk = JSON.stringify(id.slice(shared.length));
      return `
        import { chevrotain$Parser } from ${chunk};
        export { ${names.map((name) => `chevrotain$${name} as ${name}`).join(", ")} } from ${chunk};
        export class CstParser extends chevrotain$Parser {
          constructor(tokenVocabulary, config) {
            super(tokenVocabulary, { ...config, outputCst: true });
          }
        }
      `;
    },
    transform(this: void, code, id) {
      if (
        !/\/@mermaid-js\/parser\/dist\/.+\/chunk-\w+\.mjs$/.test(id) ||
        !bundledVersion(code)
      )
        return;
      const exports = names.map((name) => `${name} as chevrotain$${name}`);
      return {
        code: `${code}\nexport { ${exports.join(", ")} };\n`,
        map: null,
      };
    },
  } satisfies Plugin;
}
