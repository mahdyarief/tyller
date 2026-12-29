import { createHash } from "node:crypto";
import type { Plugin } from "vite";

const shared = "\0tyller-shared-jison?";
const parse =
  /\bparse: (\/\* @__PURE__ \*\/ __name\(function parse\(input\) \{[\s\S]*?\n(\s*)\}, "parse"\))/;
const lexer =
  /\bvar lexer(\d*) = \{\s*(EOF: 1,\s*parseError: [\s\S]*?, "stateStackSize"\)),\s*(?=options: \{)/;

// Mermaid's older diagrams each carry the same generated Jison parser and lexer
// functions. Move them to one module, named after their text, so a copy that
// differs stays separate. The grammar, rules and options stay in the diagram.
export function sharedJisonPlugin() {
  const runtimes = new Map<string, string>();
  return {
    name: "share-jison-runtime",
    apply: "build",
    enforce: "pre",
    resolveId(this: void, id) {
      return id.startsWith(shared) ? id : undefined;
    },
    load(this: void, id) {
      return runtimes.get(id);
    },
    transform(this: void, code, id) {
      if (!/\/mermaid\/dist\/chunks\/mermaid\.core\/[\w-]+\.mjs$/.test(id))
        return;
      const parser = parse.exec(code);
      const scanner = lexer.exec(code);
      if (!parser || !scanner || code.split("function parse(input)").length > 2)
        return;
      const runtime = `const __name = (value) => value;
export const parse = ${parser[1]};
export const lexer = { ${scanner[2]} };
`.replace(/^\s+/gm, "");
      const key =
        shared +
        createHash("sha256").update(runtime).digest("hex").slice(0, 16);
      runtimes.set(key, runtime);
      return {
        code: `import { parse as jison$parse, lexer as jison$lexer } from ${JSON.stringify(key)};
${code
  .replace(parse, () => "parse: jison$parse")
  .replace(lexer, () => `var lexer${scanner[1]} = { ...jison$lexer, `)}`,
        map: null,
      };
    },
  } satisfies Plugin;
}
