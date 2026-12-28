import ts from "typescript";
import type { Plugin } from "vite";

// Markmap embeds an older entities decoder. Parse5 imports its own. Share
// only identical string data, keeping each parser's code and typed array.
export function htmlEntitiesPlugin() {
  const shared = "virtual:tyller-html-entities";
  let table: string | undefined;
  return {
    name: "share-html-entities",
    apply: "build",
    enforce: "pre",
    transform(this: void, code, id) {
      if (
        !id.endsWith("/markmap-html-parser/dist/index.mjs") &&
        !id.endsWith("/entities/dist/esm/generated/decode-data-html.js")
      )
        return;
      const source = ts.createSourceFile(id, code, ts.ScriptTarget.Latest);
      const data = source.statements
        .filter(ts.isVariableStatement)
        .flatMap((statement) => statement.declarationList.declarations)
        .find((node) => node.name.getText(source) === "htmlDecodeTree");
      if (!data) return;
      // The generators use different escape sequences for the same text.
      function findTable(node: ts.Node): ts.StringLiteral | undefined {
        if (ts.isStringLiteral(node) && node.text.length > 10_000) return node;
        return ts.forEachChild(node, findTable);
      }
      const literal = findTable(data);
      if (!literal || (table && table !== literal.text)) return;
      table = literal.text;
      const before = code.slice(0, literal.getStart(source));
      const after = code.slice(literal.end);
      return {
        code: `import tyllerHtmlData from "${shared}";\n${before}tyllerHtmlData${after}`,
        map: null,
      };
    },
    resolveId(this: void, id) {
      if (id === shared) return `\0${shared}`;
    },
    load(this: void, id) {
      if (id === `\0${shared}`)
        return `export default ${JSON.stringify(table)};`;
    },
  } satisfies Plugin;
}
