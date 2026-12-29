import type { Plugin } from "vite";

// Icon paths carry up to five decimals on a 24-unit grid. Two keep every point
// within 0.005 units. The React list keys are never read.
export function iconPathsPlugin() {
  return {
    name: "compact-icon-paths",
    apply: "build",
    transform(this: void, code, id) {
      if (!/\/@hugeicons\/core-free-icons\/dist\/esm\/\w+Icon\.js$/.test(id))
        return;
      return {
        code: code
          .replace(/, key: "\w+"(?= \})/g, "")
          .replace(/\bd: "([^"]*)"/g, (attribute, path: string) =>
            // Rounding relative or arc commands could drift or join flags.
            /[^MLHVCSQTZ\d\s.,-]/.test(path)
              ? attribute
              : `d: "${path.replace(/\d+\.\d{3,}/g, (value) => String(Number(Number(value).toFixed(2))))}"`,
          ),
        map: null,
      };
    },
  } satisfies Plugin;
}
