#!/usr/bin/env node
// Fail-closed guard for the Solid2 profile. Default mode is prod (production
// identity/ports); --mode dev validates the isolated Solid2 dev profile.
// Zero external dependencies. Runs with: node scripts/check-solid-profile.mjs [--mode dev|prod] [--runtime] [--root <path>]
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const EXPECTED_IDENTIFIER = "io.github.mahdyarief.tyller.dy.solid2";
export const RELEASE_IDENTIFIERS = ["io.github.mahdyarief.tyller", "io.github.mahdyarief.tyller.dev"];
export const EXPECTED_HOST = "127.0.0.1";
export const EXPECTED_PORT = 1520;
export const EXPECTED_HMR_PORT = 1521;
export const EXPECTED_PROFILE_MARKER = ".tools/profile";
export const PROD_IDENTIFIER = "io.github.mahdyarief.tyller";
export const PROD_PORT = 1420;
export const PROD_HMR_PORT = 1421;
// dev = isolated Solid2 profile (pure validators default, back-compat);
// prod = production identity/defaults (CLI default via --mode prod).
export const PROFILE_PRESETS = {
  dev: { identifier: EXPECTED_IDENTIFIER, port: EXPECTED_PORT, hmrPort: EXPECTED_HMR_PORT, productName: null, forbiddenPorts: [1420, 1421], releaseIdentifiers: RELEASE_IDENTIFIERS },
  prod: { identifier: PROD_IDENTIFIER, port: PROD_PORT, hmrPort: PROD_HMR_PORT, productName: "Tyller", forbiddenPorts: [1520, 1521], releaseIdentifiers: ["io.github.mahdyarief.tyller.dev"] },
};
export function profileFor(opts = {}) {
  const mode = opts.mode ?? opts.profile ?? "dev";
  const preset = PROFILE_PRESETS[mode];
  if (!preset) throw new Error(`unknown profile mode "${mode}"; require "dev" or "prod"`);
  return { mode, ...preset };
}

function isPlainObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/**
 * Validate one parsed Tauri config object.
 * @param {unknown} config parsed JSON
 * @param {{label?: string, requireCore?: boolean}} [opts]
 *   requireCore=true for the base tauri.conf.json: identifier, productName and
 *   build.devUrl must be present and correct.
 *   requireCore=false for platform overrides (tauri.linux.conf.json etc.):
 *   a field is only checked when present; when present it must pass.
 * @returns {string[]} error lines (empty = pass)
 */
export function validateTauriConfig(config, opts = {}) {
  const label = opts.label ?? "tauri.conf.json";
  const requireCore = opts.requireCore ?? true;
  const P = profileFor(opts);
  const errors = [];
  const err = (m) => errors.push(`${label}: ${m}`);

  if (!isPlainObject(config)) {
    err("config must be a JSON object");
    return errors;
  }

  // identifier
  if (config.identifier === undefined) {
    if (requireCore) err(`identifier is missing; require "${P.identifier}"`);
  } else {
    if (typeof config.identifier !== "string") {
      err("identifier must be a string");
    } else if (P.releaseIdentifiers.includes(config.identifier)) {
      err(`identifier "${config.identifier}" is a release identifier; reject release app id`);
    } else if (config.identifier !== P.identifier) {
      err(`identifier must be "${P.identifier}", got "${config.identifier}"`);
    }
  }

  // productName
  if (config.productName === undefined) {
    if (requireCore) err(P.productName ? `productName is missing; require "${P.productName}"` : 'productName is missing; require a name that includes "Solid" or "Dev"');
  } else {
    if (typeof config.productName !== "string" || config.productName.length === 0) {
      err("productName must be a non-empty string");
    } else if (P.productName) {
      if (config.productName !== P.productName) {
        err(`productName must be "${P.productName}", got "${config.productName}"`);
      }
    } else if (config.productName === "Tyller") {
      err('productName "Tyller" is the plain release name; reject plain "Tyller", require "Solid" or "Dev"');
    } else if (!config.productName.includes("Solid") && !config.productName.includes("Dev")) {
      err(`productName must include "Solid" or "Dev", got "${config.productName}"`);
    }
  }

  // build.devUrl
  const devUrl = isPlainObject(config.build) ? config.build.devUrl : undefined;
  if (devUrl === undefined) {
    if (requireCore) err(`build.devUrl is missing; require loopback ${EXPECTED_HOST}:${P.port}`);
  } else {
    if (typeof devUrl !== "string") {
      err("build.devUrl must be a string");
    } else {
      if (devUrl.includes("0.0.0.0")) err(`build.devUrl must not use wildcard 0.0.0.0, got "${devUrl}"`);
      for (const fp of P.forbiddenPorts) {
        if (devUrl.includes(`:${fp}`)) {
          err(`build.devUrl must not use forbidden port ${fp}, got "${devUrl}"`);
        }
      }
      let url = null;
      try { url = new URL(devUrl); } catch { /* handled below */ }
      if (!url) {
        err(`build.devUrl is not a valid URL: "${devUrl}"`);
      } else {
        if (url.hostname !== EXPECTED_HOST) {
          err(`build.devUrl hostname must be loopback "${EXPECTED_HOST}", got "${url.hostname}"`);
        }
        if (Number(url.port) !== P.port) {
          err(`build.devUrl port must be ${P.port}, got "${url.port || "(default)"}"`);
        }
      }
    }
  }

  return errors;
}

/**
 * Validate a Vite server config object (pure, for tests).
 * Shape: { host, port, strictPort, hmr: { port, host? } | undefined }
 * @returns {string[]} error lines (empty = pass)
 */
export function validateViteConfig(config, opts = {}) {
  const label = opts.label ?? "web/vite.config.ts";
  const P = profileFor(opts);
  const errors = [];
  const err = (m) => errors.push(`${label}: ${m}`);

  if (!isPlainObject(config)) {
    err("vite server config must be an object");
    return errors;
  }

  if (config.host === "0.0.0.0" || config.host === "::" || config.host === true) {
    err(`server.host must not be wildcard 0.0.0.0, got ${JSON.stringify(config.host)}`);
  } else if (config.host !== EXPECTED_HOST) {
    // Accept explicit false only when it is not present? Brief: verify loopback host 127.0.0.1.
    // Fail closed: anything other than 127.0.0.1 is rejected.
    err(`server.host must be loopback "${EXPECTED_HOST}", got ${JSON.stringify(config.host)}`);
  }

  if (P.forbiddenPorts.includes(config.port)) {
    err(`server.port must not be forbidden port ${config.port}; require ${P.port}`);
  } else if (config.port !== P.port) {
    err(`server.port must be ${P.port}, got ${JSON.stringify(config.port)}`);
  }

  if (config.strictPort !== true) {
    err(`server.strictPort must be true, got ${JSON.stringify(config.strictPort)}`);
  }

  const hmr = config.hmr;
  if (!isPlainObject(hmr)) {
    err(`server.hmr.port must be ${P.hmrPort} (hmr missing or not an object)`);
  } else {
    if (P.forbiddenPorts.includes(hmr.port)) {
      err(`server.hmr.port must not be forbidden port ${hmr.port}; require ${P.hmrPort}`);
    } else if (hmr.port !== P.hmrPort) {
      err(`server.hmr.port must be ${P.hmrPort}, got ${JSON.stringify(hmr.port)}`);
    }
    if (hmr.host === "0.0.0.0" || hmr.host === "::") {
      err(`server.hmr.host must not be wildcard 0.0.0.0, got ${JSON.stringify(hmr.host)}`);
    } else if (hmr.host !== undefined && hmr.host !== EXPECTED_HOST) {
      err(`server.hmr.host must be loopback "${EXPECTED_HOST}" when set, got ${JSON.stringify(hmr.host)}`);
    }
  }

  return errors;
}

/**
 * Validate vite.config.ts source text (used by the CLI on the real file).
 * Fail-closed: required settings must be present as literals and
 * forbidden defaults (1420 / 1421 / 0.0.0.0) must be absent.
 * @returns {string[]} error lines (empty = pass)
 */
export function validateViteConfigText(text, opts = {}) {
  const label = opts.label ?? "web/vite.config.ts";
  const P = profileFor(opts);
  const errors = [];
  const err = (m) => errors.push(`${label}: ${m}`);

  if (typeof text !== "string" || text.length === 0) {
    err("vite config text is empty or missing (fail closed)");
    return errors;
  }

  if (/\b0\.0\.0\.0\b/.test(text)) err("vite config must not contain wildcard host 0.0.0.0");
  for (const fp of P.forbiddenPorts) {
    if (new RegExp(`\\b${fp}\\b`).test(text)) err(`vite config must not contain forbidden port ${fp}; require ${P.port}/${P.hmrPort}`);
  }

  if (!new RegExp(`["']?host["']?\\s*:\\s*["']${EXPECTED_HOST}["']`).test(text)
      && !new RegExp(`host\\s*:\\s*["']${EXPECTED_HOST}["']`).test(text)
      && !text.includes(`"${EXPECTED_HOST}"`)
      && !text.includes(`'${EXPECTED_HOST}'`)) {
    err(`server.host must be loopback "${EXPECTED_HOST}"`);
  }
  if (!new RegExp(`\\bport\\s*:\\s*${P.port}\\b`).test(text)) {
    err(`server.port must be ${P.port}`);
  }
  if (!/\bstrictPort\s*:\s*true\b/.test(text)) {
    err("server.strictPort must be true");
  }
  if (!new RegExp(`\\bport\\s*:\\s*${P.hmrPort}\\b`).test(text)) {
    err(`server.hmr.port must be ${P.hmrPort}`);
  }
  if (!/\bhmr\b/.test(text)) {
    err("server.hmr must be configured");
  }

  return errors;
}

/**
 * Runtime collision guard. In --runtime mode, XDG dirs must not be the
 * defaults ($HOME/.local/share, $HOME/.config); they must point inside
 * an isolated profile (path containing .tools/profile).
 * @param {NodeJS.ProcessEnv | Record<string,string|undefined>} env
 * @returns {string[]} error lines (empty = pass)
 */
export function validateRuntimeEnv(env = {}, opts = {}) {
  const label = opts.label ?? "runtime env";
  const errors = [];
  const err = (m) => errors.push(`${label}: ${m}`);

  const home = env.HOME ?? "";
  const checks = [
    ["XDG_DATA_HOME", home ? join(home, ".local", "share") : null],
    ["XDG_CONFIG_HOME", home ? join(home, ".config") : null],
  ];

  for (const [name, defaultPath] of checks) {
    const value = env[name];
    if (value === undefined || value === "") {
      err(`${name} is unset in --runtime mode (fail closed); set it inside ${EXPECTED_PROFILE_MARKER}/`);
      continue;
    }
    if (defaultPath && resolve(value) === resolve(defaultPath)) {
      err(`${name}="${value}" is the default path; reject default so dev runs stay isolated in ${EXPECTED_PROFILE_MARKER}/`);
      continue;
    }
    if (value === "~/.local/share" || value === "~/.config" || value.endsWith("/.local/share") && !value.includes(EXPECTED_PROFILE_MARKER) && defaultPath && resolve(value) === resolve(defaultPath)) {
      err(`${name}="${value}" points at the default location; require a path inside ${EXPECTED_PROFILE_MARKER}/`);
      continue;
    }
    if (!value.includes(EXPECTED_PROFILE_MARKER)) {
      err(`${name}="${value}" must be inside the isolated profile (${EXPECTED_PROFILE_MARKER}/)`);
    }
  }

  return errors;
}

/**
 * Combined pure validator for tests and callers with in-memory configs.
 * @param {{tauriConfigs?: Array<{label?: string, config: unknown, requireCore?: boolean}>,
 *          viteConfig?: object, viteText?: string, env?: object, runtime?: boolean}} input
 * @returns {{ok: boolean, errors: string[]}}
 */
export function validateProfile(input = {}) {
  const errors = [];
  const mode = input.mode ?? input.profile;
  try { profileFor({ mode }); } catch (e) { return { ok: false, errors: [e.message] }; }
  for (const entry of input.tauriConfigs ?? []) {
    errors.push(...validateTauriConfig(entry.config, {
      label: entry.label,
      requireCore: entry.requireCore ?? true,
      mode: entry.mode ?? mode,
    }));
  }
  if (typeof input.viteText === "string") {
    errors.push(...validateViteConfigText(input.viteText, { mode }));
  } else if (input.viteConfig !== undefined) {
    errors.push(...validateViteConfig(input.viteConfig, { mode }));
  }
  if (input.runtime) {
    errors.push(...validateRuntimeEnv(input.env ?? {}));
  }
  return { ok: errors.length === 0, errors };
}

function main(argv = process.argv.slice(2)) {
  let runtime = false;
  let mode = "prod";
  let root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--runtime") runtime = true;
    else if (arg === "--mode") {
      const next = argv[++i];
      if (!next) { console.error("ERROR: --mode requires dev|prod"); process.exit(1); }
      mode = next;
    } else if (arg.startsWith("--mode=")) {
      mode = arg.slice("--mode=".length);
    }
    else if (arg === "--root") {
      const next = argv[++i];
      if (!next) { console.error("ERROR: --root requires a path"); process.exit(1); }
      root = resolve(next);
    } else if (arg === "--help" || arg === "-h") {
      console.log("Usage: node scripts/check-solid-profile.mjs [--mode dev|prod] [--runtime] [--root <path>] (default --mode prod)");
      const P = profileFor({ mode });
      console.log(`Requires identifier "${P.identifier}", devUrl ${EXPECTED_HOST}:${P.port}, vite port ${P.port}, HMR ${P.hmrPort}.`);
      process.exit(0);
    } else {
      console.error(`ERROR: unknown argument "${arg}" (fail closed)`);
      process.exit(1);
    }
  }

  let P;
  try { P = profileFor({ mode }); } catch (e) { console.error(`ERROR: ${e.message}`); process.exit(1); }
  const errors = [];
  const okLines = [];

  // 1. Tauri configs: base + any platform overrides.
  const tauriDir = join(root, "src-tauri");
  if (!existsSync(tauriDir)) {
    errors.push("src-tauri/: directory is missing (fail closed)");
  } else {
    let names = [];
    try { names = readdirSync(tauriDir).filter((n) => /^tauri(\..+)?\.conf\.json$/.test(n)).sort(); }
    catch (e) { errors.push(`src-tauri/: cannot list directory: ${e.message}`); }
    if (names.length === 0) errors.push("src-tauri/: no tauri*.conf.json files found (fail closed)");

    for (const name of names) {
      const path = join(tauriDir, name);
      let parsed;
      try { parsed = JSON.parse(readFileSync(path, "utf8")); }
      catch (e) { errors.push(`${name}: invalid JSON: ${e.message}`); continue; }
      const requireCore = name === "tauri.conf.json";
      const fileErrors = validateTauriConfig(parsed, { label: `src-tauri/${name}`, requireCore, mode });
      if (fileErrors.length === 0) okLines.push(`OK src-tauri/${name}`);
      errors.push(...fileErrors);
    }
    if (!names.includes("tauri.conf.json")) {
      errors.push("src-tauri/tauri.conf.json: base config is missing (fail closed)");
    }
  }

  // 2. Vite config text.
  const vitePath = join(root, "web", "vite.config.ts");
  if (!existsSync(vitePath)) {
    errors.push("web/vite.config.ts: file is missing (fail closed)");
  } else {
    const text = readFileSync(vitePath, "utf8");
    const viteErrors = validateViteConfigText(text, { label: "web/vite.config.ts", mode });
    if (viteErrors.length === 0) okLines.push("OK web/vite.config.ts");
    errors.push(...viteErrors);
  }

  // 3. Runtime env (only with --runtime).
  if (runtime) {
    const envErrors = validateRuntimeEnv(process.env, { label: "runtime env" });
    if (envErrors.length === 0) okLines.push("OK runtime env (XDG isolation)");
    errors.push(...envErrors);
  }

  for (const line of okLines) console.log(line);
  if (errors.length > 0) {
    for (const line of errors) console.error(`ERROR: ${line}`);
    console.error(`check-solid-profile: FAIL (${errors.length} error${errors.length === 1 ? "" : "s"})`);
    process.exit(1);
  }
  console.log("check-solid-profile: PASS");
  process.exit(0);
}

const isMain = (() => {
  try { return import.meta.url === pathToFileURL(resolve(process.argv[1] ?? "")).href; }
  catch { return false; }
})();

if (isMain) main();
