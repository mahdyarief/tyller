"use strict";
// Fetches the two programs for this platform from the GitHub release of this
// package's version and checks them against the checksum the release wrote
// into checksums.json. The launcher runs this on the first start: npm 12 no
// longer runs install scripts unless a person allows them.
const { execFileSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const checksums = require("./checksums.json");
const { version } = require("./package.json");

const TARGETS = {
  "linux-x64": "x86_64-unknown-linux-gnu",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "win32-x64": "x86_64-pc-windows-msvc",
};
// Beside the package, so `npm uninstall` removes them; a package that an
// administrator installed is not writable, then they go to the person's cache.
function writable(folder) {
  try {
    fs.accessSync(folder, fs.constants.W_OK);
    return true;
  } catch {
    return false;
  }
}
const dir = writable(__dirname)
  ? path.join(__dirname, "programs")
  : path.join(os.homedir(), ".cache", "tyller", `npm-${version}`);

function program(name) {
  return path.join(dir, process.platform === "win32" ? `${name}.exe` : name);
}

async function install() {
  const target = TARGETS[`${process.platform}-${process.arch}`];
  if (!target)
    throw new Error(
      `there is no Tyller program for ${process.platform} ${process.arch}. Supported: ${Object.keys(TARGETS).join(", ")}.`,
    );
  if (
    process.platform === "linux" &&
    !process.report.getReport().header.glibcVersionRuntime
  )
    throw new Error(
      "the Tyller program for Linux needs glibc; this system uses another C library.",
    );
  const file = `tyller-${target}.tar.gz`;
  const expected = checksums[file];
  if (!expected)
    throw new Error(
      `this package has no checksum for ${file}, so it was not made by a Tyller release.`,
    );
  // The checksum is fixed in the package, so another address cannot change what is installed.
  const base =
    process.env.TYLLER_RELEASE_BASE ||
    `https://github.com/mahdyarief/tyller/releases/download/v${version}`;
  const url = `${base}/${file}`;
  let response;
  try {
    response = await fetch(url);
  } catch (error) {
    throw new Error(
      `could not download ${url}: ${error.cause?.message || error.message}. Check the network and run the command again.`,
    );
  }
  if (!response.ok)
    throw new Error(`could not download ${url}: HTTP ${response.status}.`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const actual = createHash("sha256").update(bytes).digest("hex");
  if (actual !== expected)
    throw new Error(
      `${url} has the wrong checksum (expected ${expected}, got ${actual}). Nothing was installed.`,
    );
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, file), bytes);
  // A relative name: GNU tar reads `C:\…` as a remote host.
  execFileSync("tar", ["-xzf", file], { cwd: dir, stdio: "inherit" });
  fs.rmSync(path.join(dir, file));
}

function fail(error) {
  console.error(`tyller: ${error.message}`);
  process.exit(1);
}

module.exports = { fail, install, program };
