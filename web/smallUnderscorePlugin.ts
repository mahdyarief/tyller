import type { Plugin } from "vite";

const small = "\0tyller-small-underscore";

// Everything mammoth, lop and duck call on underscore. They require() it, which
// keeps the whole library; only these functions ship.
export const UNDERSCORE_FUNCTIONS = [
  "any",
  "clone",
  "extend",
  "filter",
  "find",
  "findIndex",
  "flatten",
  "foldl",
  "forEach",
  "has",
  "indexBy",
  "invert",
  "invoke",
  "isArray",
  "isEqual",
  "isFunction",
  "isString",
  "last",
  "map",
  "pluck",
  "range",
  "size",
  "some",
  "sortBy",
  "values",
  "zip",
];

export function smallUnderscorePlugin() {
  let library = "";
  return {
    name: "small-underscore",
    apply: "build",
    enforce: "pre",
    async resolveId(id, importer) {
      if (
        id !== "underscore" ||
        !/\/node_modules\/(mammoth|lop|duck)\//.test(importer ?? "")
      )
        return;
      const found = await this.resolve("underscore/modules/index.js", importer);
      if (!found) return;
      library = found.id;
      return small;
    },
    load(id) {
      if (id === small)
        return `export { ${UNDERSCORE_FUNCTIONS.join(", ")} } from ${JSON.stringify(library)};`;
    },
  } satisfies Plugin;
}
