// @vitest-environment node
import { expect, it } from "vitest";
import { sharedMermaidIconPlugin } from "../../../sharedMermaidIconPlugin.ts";

const file = (name: string) =>
  `/deps/mermaid/dist/chunks/mermaid.core/${name}.mjs`;
const icon = (step: string) => `M12.258.001${step.repeat(3000)}z`;
const diagram = (name: string, path: string) =>
  `const ${name} = "${name}";\nelem.attr("d",\n  "${path}"\n);`;
const imported = (code = "") => /from "(.+)";/.exec(code)?.[1];

it("shares one long icon path and keeps the rest of each diagram", () => {
  const plugin = sharedMermaidIconPlugin();
  const path = icon("l.2-.1");
  const [c4, sequence] = ["c4", "sequence"].map(
    (name) => plugin.transform(diagram(name, path), file(name))?.code,
  );
  expect(imported(c4)).toBeTruthy();
  expect(imported(sequence)).toBe(imported(c4));
  expect(sequence).toContain(
    'const sequence = "sequence";\nelem.attr("d",\n  icon$path\n);',
  );
  const id = JSON.parse(`"${imported(c4)}"`) as string;
  expect(plugin.resolveId(id)).toBe(id);
  expect(plugin.load(id)).toBe(`export default "${path}";`);
});

it("keeps another path apart and leaves other files alone", () => {
  const plugin = sharedMermaidIconPlugin();
  const code = diagram("a", icon("l.2-.1"));
  const own = imported(plugin.transform(code, file("a"))?.code);
  const other = diagram("b", icon("l.3-.1"));
  expect(imported(plugin.transform(other, file("b"))?.code)).not.toBe(own);
  expect(plugin.transform(code, "/src/a.mjs")).toBeUndefined();
  expect(plugin.transform(diagram("a", "M1 2z"), file("a"))).toBeUndefined();
});
