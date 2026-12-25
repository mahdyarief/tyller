import type {
  GithubFiles_Serialize,
  GithubItem_Serialize,
  GithubPull_Serialize,
} from "@/core/commands";

export const repo = { host: "github.com", owner: "ada", name: "harbor" };

export const check = (
  name: string,
  state: "failed" | "running" | "passed" | "skipped",
) => ({ name, workflow: "CI", state, url: `https://github.com/run/${name}` });

export const pull = (
  extra: Partial<GithubPull_Serialize> = {},
): GithubPull_Serialize => ({
  base: "main",
  head: "fix/cart",
  from: null,
  baseSha: "b1",
  headSha: "h1",
  added: 2,
  removed: 1,
  files: 1,
  checks: { state: "passed", list: [check("test", "passed")], cut: false },
  mergeable: "yes",
  allowed: true,
  methods: ["squash", "rebase"],
  ...extra,
});

export const item = (
  extra: Partial<GithubItem_Serialize> = {},
): GithubItem_Serialize => ({
  repo,
  number: 7,
  title: "Keep the cart",
  url: "https://github.com/ada/harbor/pull/7",
  state: "open",
  author: "grace",
  body: "",
  createdAt: new Date(Date.now() - 2 * 86_400_000).toISOString(),
  pull: pull(),
  comments: [],
  earlier: 0,
  ...extra,
});

export const files = (path = "src/cart.ts"): GithubFiles_Serialize => ({
  files: [
    {
      path,
      oldPath: null,
      status: "modified",
      added: 1,
      removed: 1,
      binary: false,
      submodule: false,
      symlink: false,
      approximate: false,
      conflict: false,
    },
  ],
  patches: [
    {
      path,
      truncated: false,
      hunks: [
        {
          id: "change-1",
          header: "@@ -1 +1 @@",
          oldStart: 1,
          oldLines: 1,
          newStart: 1,
          newLines: 1,
          added: 1,
          removed: 1,
          lines: [
            {
              kind: "remove",
              text: "old cart",
              oldLine: 1,
              newLine: null,
              noNewline: false,
            },
            {
              kind: "add",
              text: "new cart",
              oldLine: null,
              newLine: 1,
              noNewline: false,
            },
          ],
        },
      ],
    },
  ],
  truncated: false,
});
