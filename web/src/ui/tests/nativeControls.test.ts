import { globSync, readFileSync } from "node:fs";
import ts from "typescript";
import { expect, it } from "vitest";

// Paths are relative to web/src. Each exception needs a reason.
const exceptions: { file: string; control: string; reason: string }[] = [];

function controls(file: string, source: string) {
  const found: string[] = [];
  if (!/<(?:input|details|select)\b|window\s*[.[]\s*["']?(?:alert|confirm|prompt)/.test(source)) return found;
  const root = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true);
  function visit(node: ts.Node) {
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tag = node.tagName.getText(root);
      if (tag === "details" || tag === "select") found.push(tag);
      if (tag === "input") {
        for (const attr of node.attributes.properties) {
          if (!ts.isJsxAttribute(attr) || attr.name.getText(root) !== "type") continue;
          const value = attr.initializer;
          const type = value && ts.isJsxExpression(value) ? value.expression : value;
          if (type && ts.isStringLiteralLike(type) && /^(checkbox|radio|date|number|search)$/i.test(type.text))
            found.push(type.text);
        }
      }
    }
    if (ts.isCallExpression(node)) {
      const call = node.expression;
      if (ts.isPropertyAccessExpression(call) || ts.isElementAccessExpression(call)) {
        const name = ts.isPropertyAccessExpression(call) ? call.name : call.argumentExpression;
        if (call.expression.getText(root) === "window" &&
            (ts.isIdentifier(name) || ts.isStringLiteral(name)) && /^(confirm|alert|prompt)$/.test(name.text))
          found.push(`window.${name.text}`);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(root);
  return found;
}

it("detects raw controls while allowing shared primitives and ordinary inputs", () => {
  expect(controls("view.tsx", `window.confirm("Undo"); window.alert("Error"); window["prompt"]();
    <><input type={'date'} /><input type="search"/><input type="checkbox"/><input type="radio"/>
    <input type="number"/><select/><details/><Checkbox/><input type="text"/></>`))
    .toEqual(["window.confirm", "window.alert", "window.prompt", "date", "search", "checkbox", "radio", "number", "select", "details"]);
});

it("keeps native controls behind web/src/ui", () => {
  const files = globSync("web/src/**/*.{ts,tsx}");
  expect(files.length).toBeGreaterThan(0);
  const found = files
    .map(file => file.replaceAll("\\", "/"))
    .filter(file => !file.startsWith("web/src/ui/") && !file.includes("/tests/") && !/\.(test|spec|d)\.tsx?$/.test(file))
    .flatMap(path => {
      const file = path.slice("web/src/".length);
      return controls(file, readFileSync(path, "utf8")).map(control => `${file}: ${control}`);
    });
  expect(found.sort()).toEqual(exceptions.map(({ file, control }) => `${file}: ${control}`).sort());
});
