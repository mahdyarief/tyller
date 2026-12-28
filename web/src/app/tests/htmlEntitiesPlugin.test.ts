// @vitest-environment node
import { expect, it } from "vitest";
import { htmlEntitiesPlugin } from "../../../htmlEntitiesPlugin.ts";

const markmap = "/deps/markmap-html-parser/dist/index.mjs";
const entities = "/deps/entities/dist/esm/generated/decode-data-html.js";
const text = "a".repeat(10_001);

it("shares equivalent HTML data while retaining each decoder's array", () => {
  const plugin = htmlEntitiesPlugin();
  const source = (value: string) =>
    `const htmlDecodeTree = new Uint16Array("${value}".split("").map(c => c.charCodeAt(0)))`;
  const a = plugin.transform(source(`${text}\\u2603`), markmap);
  const b = plugin.transform(source(`${text}☃`), entities);
  expect(a?.code).toContain("new Uint16Array(tyllerHtmlData.split");
  expect(b?.code).toBe(a?.code);
  const id = plugin.resolveId("virtual:tyller-html-entities");
  expect(plugin.load(id ?? "")).toBe(`export default "${text}☃";`);
  expect(plugin.transform(source(`${text}x`), entities)).toBeUndefined();
  expect(plugin.transform(source(text), "/unrelated.js")).toBeUndefined();
  expect(plugin.transform("export default []", entities)).toBeUndefined();
});
