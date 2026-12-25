import { describe, expect, it } from "vitest";
import {
  isIgnored,
  normalizeRel,
  parseImports,
  parseTsConfig,
  resolveCandidate,
  specifierTarget,
} from "../parser";

describe("parseImports", () => {
  it("reads static imports, re-exports, dynamic and require calls", () => {
    const source = `
      // import "./commented";
      import "./side";
      import { a } from "./a";
      export * from "./b";
      export { c } from './c';
      const lazy = () => import("./lazy");
      const name = "./dynamic";
      import(name);
      const legacy = require("./legacy");
      const text = "import './inside-string'";
      const meta = import.meta.url;
    `;
    const { imports, dynamicUnresolved } = parseImports(source);
    expect(imports).toEqual([
      { specifier: "./side", kind: "static" },
      { specifier: "./a", kind: "static" },
      { specifier: "./b", kind: "static" },
      { specifier: "./c", kind: "static" },
      { specifier: "./lazy", kind: "dynamic" },
      { specifier: "./legacy", kind: "require" },
    ]);
    expect(dynamicUnresolved).toBe(1);
  });

  it("does not split on comment markers inside strings", () => {
    expect(
      parseImports('const url = "http://x/*y*/";\nimport "./a";').imports,
    ).toEqual([{ specifier: "./a", kind: "static" }]);
  });
});

describe("parseTsConfig", () => {
  it("reads paths and baseUrl from a commented tsconfig", () => {
    const config = parseTsConfig(`{
      // comment
      "compilerOptions": {
        "baseUrl": ".",
        "paths": { "@/*": ["src/*"], "~lib": ["lib/index.ts"], },
      },
    }`);
    expect(config).toEqual({
      baseUrl: ".",
      paths: { "@/*": ["src/*"], "~lib": ["lib/index.ts"] },
    });
  });

  it("returns null for invalid JSON", () => {
    expect(parseTsConfig("{ nope")).toBeNull();
  });
});

describe("resolution helpers", () => {
  it("normalizes paths and rejects escaping above root", () => {
    expect(normalizeRel("src/./a/../b.ts")).toBe("src/b.ts");
    expect(normalizeRel("../outside")).toBeNull();
  });

  it("resolves extensionless and .js-rewritten specifiers", () => {
    const files = new Set(["src/a.ts", "src/b.tsx", "src/dir/index.ts"]);
    expect(resolveCandidate("src/a", files)).toBe("src/a.ts");
    expect(resolveCandidate("src/b", files)).toBe("src/b.tsx");
    expect(resolveCandidate("src/a.js", files)).toBe("src/a.ts");
    expect(resolveCandidate("src/dir", files)).toBe("src/dir/index.ts");
    expect(resolveCandidate("src/missing", files)).toBeNull();
  });

  it("maps alias specifiers and leaves bare packages external", () => {
    const config = { baseUrl: ".", paths: { "@/*": ["src/*"] } };
    expect(specifierTarget("src/x.ts", "@/utils/a", config)).toEqual({
      candidate: "src/utils/a",
      maybeInternal: true,
    });
    expect(specifierTarget("src/x.ts", "./a", config)).toEqual({
      candidate: "src/a",
      maybeInternal: true,
    });
    expect(specifierTarget("src/x.ts", "solid-js", config)).toEqual({
      candidate: "solid-js",
      maybeInternal: false,
    });
    expect(
      specifierTarget("src/x.ts", "solid-js", { baseUrl: null, paths: {} }),
    ).toBeNull();
  });

  it("ignores dependency and build directories", () => {
    expect(isIgnored("node_modules/a/index.js")).toBe(true);
    expect(isIgnored("dist/a.js")).toBe(true);
    expect(isIgnored("web/.cache/a.ts")).toBe(true);
    expect(isIgnored("src/app.min.js")).toBe(true);
    expect(isIgnored("src/a.ts")).toBe(false);
  });
});
