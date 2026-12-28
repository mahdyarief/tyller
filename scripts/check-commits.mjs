import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const conventional =
  /^(feat|fix|chore|docs|perf|refactor|test|build|ci|security)(\([^()\s]+\))?!?: \S/;
// Existing release tooling writes a version-only subject.
const release = /^Bump version to \d+\.\d+\.\d+(?:-[\w.-]+)?$/;

export function validSubject(subject) {
  return conventional.test(subject) || release.test(subject);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [, , base, head] = process.argv;
  const sha = /^[a-f0-9]{40}$/;
  if (!sha.test(base) || !sha.test(head)) throw new Error("Expected base and head SHAs");
  const log = execFileSync(
    "git",
    ["log", "--no-merges", "--format=%H %s", `${base}..${head}`, "--"],
    { encoding: "utf8" },
  );
  for (const line of log.split("\n")) {
    if (!line || validSubject(line.slice(41))) continue;
    console.error(`${line.slice(0, 12)} needs a Conventional Commit subject. See CONTRIBUTING.md.`);
    process.exitCode = 1;
  }
}
