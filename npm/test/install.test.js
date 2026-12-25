"use strict";
// Packs this package, installs it into a throwaway prefix against a local
// fake release, and runs the commands it gives. Unix only: the fake programs
// are shell scripts.
const assert = require("node:assert");
const { execFile, execFileSync } = require("node:child_process");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { after, before, test } = require("node:test");
const { promisify } = require("node:util");

const exec = promisify(execFile);
const target = {
  "linux-x64": "x86_64-unknown-linux-gnu",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
}[`${process.platform}-${process.arch}`];
const file = `tyller-${target}.tar.gz`;
const work = fs.mkdtempSync(path.join(os.tmpdir(), "tyller-npm-"));
const release = path.join(work, "release");
let server;
let base;
let tarball;

before(async () => {
  const programs = path.join(work, "programs");
  fs.mkdirSync(programs);
  fs.mkdirSync(release);
  for (const name of ["tyller", "tyller-cli"])
    fs.writeFileSync(
      path.join(programs, name),
      `#!/bin/sh\necho "${name} install=$TYLLER_INSTALL args=$*"\nexit 7\n`,
      { mode: 0o755 },
    );
  execFileSync("tar", ["-czf", path.join(release, file), "-C", programs, "."]);
  const sum = createHash("sha256")
    .update(fs.readFileSync(path.join(release, file)))
    .digest("hex");

  // The package as the release job makes it: this folder plus the checksums.
  const source = path.join(work, "package");
  fs.cpSync(path.join(__dirname, ".."), source, {
    recursive: true,
    filter: (from) => path.basename(from) !== "programs",
  });
  fs.writeFileSync(
    path.join(source, "checksums.json"),
    JSON.stringify({ [file]: sum }),
  );
  const { stdout } = await exec("npm", ["pack", "--json"], { cwd: source });
  // An array up to npm 11, an object by package name from npm 12.
  const packed = Object.values(JSON.parse(stdout))[0];
  assert.deepStrictEqual(packed.files.map((entry) => entry.path).sort(), [
    "README.md",
    "bin/tyller-cli.js",
    "bin/tyller.js",
    "checksums.json",
    "install.js",
    "package.json",
    "run.js",
  ]);
  tarball = path.join(source, packed.filename);

  server = http.createServer((request, response) => {
    const asset = path.join(release, request.url);
    if (!fs.existsSync(asset)) return response.writeHead(404).end();
    response.end(fs.readFileSync(asset));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}`;
});

after(() => {
  server.close();
  fs.rmSync(work, { recursive: true });
});

async function installed(name) {
  const prefix = path.join(work, name);
  await exec("npm", [
    "install", "-g", "--prefix", prefix, "--offline", "--no-audit", "--no-fund", tarball,
  ]);
  return prefix;
}

function run(prefix, name, args, env) {
  return exec(path.join(prefix, "bin", name), args, {
    env: { ...process.env, TYLLER_RELEASE_BASE: base, ...env },
  }).catch((error) => error);
}

const programsIn = (prefix) =>
  path.join(prefix, "lib", "node_modules", "tyller", "programs");

test("npm install -g gives tyller and tyller-cli, which pass arguments and the exit code on", async () => {
  const prefix = await installed("prefix");
  for (const name of ["tyller", "tyller-cli"]) {
    const result = await run(prefix, name, ["--remote-serve", "a b"]);
    assert.strictEqual(result.stdout, `${name} install=npm args=--remote-serve a b\n`);
    assert.strictEqual(result.code, 7);
  }
  assert.deepStrictEqual(fs.readdirSync(programsIn(prefix)).sort(), ["tyller", "tyller-cli"]);
});

test("a changed download is refused and nothing is installed", async () => {
  const prefix = await installed("tampered");
  const good = fs.readFileSync(path.join(release, file));
  const changed = Buffer.from(good);
  changed[changed.length - 1] ^= 1;
  fs.writeFileSync(path.join(release, file), changed);
  const result = await run(prefix, "tyller", []);
  fs.writeFileSync(path.join(release, file), good);
  assert.match(result.stderr, /^tyller: .* has the wrong checksum .*Nothing was installed/);
  assert.strictEqual(result.code, 1);
  assert.ok(!fs.existsSync(programsIn(prefix)));
});

test("a failed download says what could not be fetched", async () => {
  const prefix = await installed("missing");
  const result = await run(prefix, "tyller", [], { TYLLER_RELEASE_BASE: `${base}/none` });
  assert.match(result.stderr, /^tyller: could not download http:.*HTTP 404/);
  const refused = await run(prefix, "tyller", [], { TYLLER_RELEASE_BASE: "http://127.0.0.1:1" });
  assert.match(refused.stderr, /^tyller: could not download http:.*Check the network/);
});

test("a package the person may not write keeps the programs in their cache", async () => {
  const prefix = await installed("readonly");
  const home = path.join(work, "home");
  const packageDir = path.dirname(programsIn(prefix));
  fs.chmodSync(packageDir, 0o555);
  const result = await run(prefix, "tyller", ["x"], { HOME: home });
  fs.chmodSync(packageDir, 0o755);
  assert.strictEqual(result.stdout, "tyller install=npm args=x\n");
  assert.ok(fs.existsSync(path.join(home, ".cache", "tyller", "npm-1.0.0", "tyller")));
});

test("an unsupported platform gets a clear message", async () => {
  const script = `Object.defineProperty(process, "platform", { value: "freebsd" });
    require(${JSON.stringify(path.join(__dirname, "..", "install.js"))}).install().catch((e) => console.log(e.message));`;
  const { stdout } = await exec(process.execPath, ["-e", script]);
  assert.match(stdout, /^there is no Tyller program for freebsd /);
});
