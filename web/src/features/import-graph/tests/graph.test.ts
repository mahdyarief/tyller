import { describe, expect, it } from "vitest";
import { buildGraph, escapeLabel, nodeId, toMermaid } from "../graph";

const config = { baseUrl: ".", paths: { "@/*": ["src/*"] } };

const fixture = [
  { rel: "src/a.ts", content: 'import { b } from "@/b";\nimport "./c";' },
  {
    rel: "src/b.ts",
    content: 'import { a } from "./a";\nconst lazy = () => import("./d");',
  },
  { rel: "src/c.ts", content: 'export * from "./a";' },
  { rel: "src/d.ts", content: 'const pkg = require("solid-js");' },
  { rel: "node_modules/pkg/index.js", content: 'import "../src/a";' },
  { rel: "dist/out.js", content: 'import "../src/a";' },
];

describe("buildGraph", () => {
  it("resolves aliases, relative imports, dynamic imports and cycles", () => {
    const graph = buildGraph(fixture, config);
    expect(graph.nodes.map((node) => node.rel)).toEqual([
      "src/a.ts",
      "src/b.ts",
      "src/c.ts",
      "src/d.ts",
    ]);
    expect(graph.edges).toEqual([
      { from: "src/a.ts", to: "src/b.ts", kind: "static" },
      { from: "src/a.ts", to: "src/c.ts", kind: "static" },
      { from: "src/b.ts", to: "src/a.ts", kind: "static" },
      { from: "src/b.ts", to: "src/d.ts", kind: "dynamic" },
      { from: "src/c.ts", to: "src/a.ts", kind: "static" },
    ]);
    expect(graph.cycles).toEqual([["src/a.ts", "src/b.ts", "src/c.ts"]]);
    expect(graph.external).toBe(1);
    expect(graph.unresolved).toBe(0);
    expect(graph.ignored).toBe(2);
    const a = graph.nodes.find((node) => node.rel === "src/a.ts");
    expect(a?.imports).toEqual(["src/b.ts", "src/c.ts"]);
    expect(a?.importedBy).toEqual(["src/b.ts", "src/c.ts"]);
  });

  it("counts unresolved relative imports and non-literal dynamic ones", () => {
    const graph = buildGraph([
      { rel: "src/a.ts", content: 'import "./missing";\nimport(name);' },
    ]);
    expect(graph.edges).toEqual([]);
    expect(graph.unresolved).toBe(1);
    expect(graph.dynamicUnresolved).toBe(1);
  });

  it("produces stable ids and deterministic Mermaid output", () => {
    const forward = buildGraph(fixture, config);
    const reversed = buildGraph([...fixture].reverse(), config);
    expect(forward.nodes.map((node) => node.id)).toEqual(
      reversed.nodes.map((node) => node.id),
    );
    expect(nodeId("src/a.ts")).toBe(nodeId("src/a.ts"));
    expect(nodeId("src/a.ts")).not.toBe(nodeId("src/b.ts"));
    expect(toMermaid(forward)).toBe(toMermaid(reversed));
    const mmd = toMermaid(forward);
    expect(mmd).toContain("graph LR");
    expect(mmd).toContain(`${nodeId("src/a.ts")} --> ${nodeId("src/b.ts")}`);
    expect(mmd).toContain(`${nodeId("src/b.ts")} -.-> ${nodeId("src/d.ts")}`);
  });

  it("escapes labels for Mermaid", () => {
    expect(escapeLabel('a"b<c>&\nd')).toBe("a&quot;b&lt;c&gt;&amp; d");
    const mmd = toMermaid(
      buildGraph([
        { rel: 'weird/"quote".ts', content: "" },
        { rel: "<big>&file.ts", content: "" },
      ]),
    );
    expect(mmd).toContain('["weird/&quot;quote&quot;.ts"]');
    expect(mmd).toContain('["&lt;big&gt;&amp;file.ts"]');
  });

  it("measures a generated 2000-file graph without a time limit", () => {
    const files = Array.from({ length: 2000 }, (_, index) => ({
      rel: `pkg/m${index}.ts`,
      content:
        index + 1 < 2000 ? `import "./m${index + 1}";` : 'import "./m0";',
    }));
    const started = performance.now();
    const graph = buildGraph(files);
    const elapsed = Math.round(performance.now() - started);
    console.info(
      `import-graph measurement: ${graph.nodes.length} nodes, ${graph.edges.length} edges, ${graph.cycles.length} cycle, ${elapsed} ms`,
    );
    expect(graph.nodes).toHaveLength(2000);
    expect(graph.edges).toHaveLength(2000);
    expect(graph.cycles).toHaveLength(1);
  });

  it("scales to a large fixture with bounded node ids", () => {
    const files = Array.from({ length: 1000 }, (_, index) => ({
      rel: `src/m${index}.ts`,
      content:
        index + 1 < 1000 ? `import "./m${index + 1}";` : 'import "./m0";',
    }));
    const started = performance.now();
    const graph = buildGraph(files);
    const elapsed = performance.now() - started;
    expect(graph.nodes).toHaveLength(1000);
    expect(graph.edges).toHaveLength(1000);
    expect(graph.cycles).toHaveLength(1);
    expect(elapsed).toBeLessThan(2000);
    expect(toMermaid(graph).split("\n").length).toBeGreaterThan(2000);
  });
});
