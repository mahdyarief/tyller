import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  EXPECTED_IDENTIFIER,
  validateProfile,
  validateRuntimeEnv,
  validateTauriConfig,
  validateViteConfig,
  validateViteConfigText,
} from "../check-solid-profile.mjs";

const goodTauri = {
  productName: "Tyller Solid Dev",
  identifier: EXPECTED_IDENTIFIER,
  build: { devUrl: "http://127.0.0.1:1520" },
  bundle: { createUpdaterArtifacts: false },
  plugins: { updater: { endpoints: [] } },
};

const goodViteObject = {
  host: "127.0.0.1",
  port: 1520,
  strictPort: true,
  hmr: { protocol: "ws", host: "127.0.0.1", port: 1521 },
};

const goodViteText = `
export default defineConfig(() => ({
  server: {
    host: "127.0.0.1",
    port: 1520,
    strictPort: true,
    hmr: { protocol: "ws", host: "127.0.0.1", port: 1521 },
  },
}));
`;

const goodEnv = {
  HOME: "/home/ada",
  XDG_DATA_HOME: "/home/ada/code/tyller-solid2/.tools/profile/data",
  XDG_CONFIG_HOME: "/home/ada/code/tyller-solid2/.tools/profile/config",
};

describe("PASS cases", () => {
  test("isolated Tauri config passes", () => {
    assert.deepEqual(validateTauriConfig(goodTauri), []);
  });

  test("platform override without core fields passes", () => {
    assert.deepEqual(
      validateTauriConfig({ app: { windows: [] } }, { requireCore: false }),
      [],
    );
  });

  test("isolated Vite object passes", () => {
    assert.deepEqual(validateViteConfig(goodViteObject), []);
  });

  test("isolated Vite text passes", () => {
    assert.deepEqual(validateViteConfigText(goodViteText), []);
  });

  test("isolated runtime env passes", () => {
    assert.deepEqual(validateRuntimeEnv(goodEnv), []);
  });

  test("combined validateProfile passes", () => {
    const result = validateProfile({
      tauriConfigs: [{ config: goodTauri }],
      viteConfig: goodViteObject,
      env: goodEnv,
      runtime: true,
    });
    assert.equal(result.ok, true);
    assert.deepEqual(result.errors, []);
  });
});

describe("FAIL-CLOSED: Tauri", () => {
  test("release identifier io.github.mahdyarief.tyller is rejected", () => {
    const errors = validateTauriConfig({ ...goodTauri, identifier: "io.github.mahdyarief.tyller" });
    assert.ok(errors.some((e) => e.includes("release identifier")));
  });

  test("release identifier io.github.mahdyarief.tyller.dev is rejected", () => {
    const errors = validateTauriConfig({ ...goodTauri, identifier: "io.github.mahdyarief.tyller.dev" });
    assert.ok(errors.some((e) => e.includes("release identifier")));
  });

  test("missing identifier fails closed", () => {
    const { identifier, ...rest } = goodTauri;
    const errors = validateTauriConfig(rest);
    assert.ok(errors.some((e) => e.includes("identifier is missing")));
  });

  test('plain productName "Tyller" is rejected', () => {
    const errors = validateTauriConfig({ ...goodTauri, productName: "Tyller" });
    assert.ok(errors.some((e) => e.includes('plain "Tyller"')));
  });

  test("productName without Solid or Dev is rejected", () => {
    const errors = validateTauriConfig({ ...goodTauri, productName: "Other App" });
    assert.ok(errors.some((e) => e.includes('include "Solid" or "Dev"')));
  });

  test("devUrl on port 1420 is rejected", () => {
    const errors = validateTauriConfig({
      ...goodTauri,
      build: { devUrl: "http://127.0.0.1:1420" },
    });
    assert.ok(errors.some((e) => e.includes("1420") || e.includes("1520")));
  });

  test("devUrl on 0.0.0.0 is rejected", () => {
    const errors = validateTauriConfig({
      ...goodTauri,
      build: { devUrl: "http://0.0.0.0:1520" },
    });
    assert.ok(errors.some((e) => e.includes("0.0.0.0")));
  });

  test("devUrl on localhost is rejected (must be 127.0.0.1)", () => {
    const errors = validateTauriConfig({
      ...goodTauri,
      build: { devUrl: "http://localhost:1520" },
    });
    assert.ok(errors.some((e) => e.includes("127.0.0.1")));
  });

  test("override with bad identifier present fails", () => {
    const errors = validateTauriConfig(
      { identifier: "io.github.mahdyarief.tyller" },
      { requireCore: false },
    );
    assert.ok(errors.length > 0);
  });

  test("non-object config fails closed", () => {
    assert.ok(validateTauriConfig(null).length > 0);
    assert.ok(validateTauriConfig("nope").length > 0);
  });
});

describe("FAIL-CLOSED: Vite", () => {
  test("port 1420 is rejected", () => {
    const errors = validateViteConfig({ ...goodViteObject, port: 1420 });
    assert.ok(errors.some((e) => e.includes("1420")));
  });

  test("host 0.0.0.0 is rejected", () => {
    const errors = validateViteConfig({ ...goodViteObject, host: "0.0.0.0" });
    assert.ok(errors.some((e) => e.includes("0.0.0.0")));
  });

  test("host false (env-driven upstream default) is rejected", () => {
    const errors = validateViteConfig({ ...goodViteObject, host: false });
    assert.ok(errors.length > 0);
  });

  test("strictPort not true is rejected", () => {
    const errors = validateViteConfig({ ...goodViteObject, strictPort: false });
    assert.ok(errors.some((e) => e.includes("strictPort")));
  });

  test("missing HMR is rejected", () => {
    const { hmr, ...rest } = goodViteObject;
    const errors = validateViteConfig(rest);
    assert.ok(errors.some((e) => e.includes("hmr")));
  });

  test("HMR port 1421 is rejected", () => {
    const errors = validateViteConfig({
      ...goodViteObject,
      hmr: { host: "127.0.0.1", port: 1421 },
    });
    assert.ok(errors.some((e) => e.includes("1421") || e.includes("1521")));
  });

  test("text with port 1420 fails", () => {
    const errors = validateViteConfigText(goodViteText.replace("1520", "1420"));
    assert.ok(errors.length > 0);
  });

  test("text with 0.0.0.0 fails", () => {
    const errors = validateViteConfigText(goodViteText.replaceAll("127.0.0.1", "0.0.0.0"));
    assert.ok(errors.some((e) => e.includes("0.0.0.0")));
  });

  test("text without strictPort fails", () => {
    const errors = validateViteConfigText(goodViteText.replace("strictPort: true", "strictPort: false"));
    assert.ok(errors.some((e) => e.includes("strictPort")));
  });

  test("empty text fails closed", () => {
    assert.ok(validateViteConfigText("").length > 0);
  });
});

describe("FAIL-CLOSED: runtime env", () => {
  test("default XDG_DATA_HOME is rejected", () => {
    const errors = validateRuntimeEnv({
      HOME: "/home/ada",
      XDG_DATA_HOME: "/home/ada/.local/share",
      XDG_CONFIG_HOME: "/home/ada/code/tyller-solid2/.tools/profile/config",
    });
    assert.ok(errors.some((e) => e.includes("XDG_DATA_HOME")));
  });

  test("default XDG_CONFIG_HOME is rejected", () => {
    const errors = validateRuntimeEnv({
      HOME: "/home/ada",
      XDG_DATA_HOME: "/home/ada/code/tyller-solid2/.tools/profile/data",
      XDG_CONFIG_HOME: "/home/ada/.config",
    });
    assert.ok(errors.some((e) => e.includes("XDG_CONFIG_HOME")));
  });

  test("unset XDG vars fail closed in runtime mode", () => {
    const errors = validateRuntimeEnv({ HOME: "/home/ada" });
    assert.ok(errors.length >= 2);
  });

  test("XDG path outside .tools/profile is rejected", () => {
    const errors = validateRuntimeEnv({
      HOME: "/home/ada",
      XDG_DATA_HOME: "/tmp/somewhere-else",
      XDG_CONFIG_HOME: "/home/ada/code/tyller-solid2/.tools/profile/config",
    });
    assert.ok(errors.some((e) => e.includes("XDG_DATA_HOME")));
  });
});

describe("combined FAIL-CLOSED", () => {
  test("upstream release config fails combined validation", () => {
    const result = validateProfile({
      tauriConfigs: [{
        config: {
          productName: "Tyller",
          identifier: "io.github.mahdyarief.tyller",
          build: { devUrl: "http://localhost:1420" },
          bundle: { createUpdaterArtifacts: true },
          plugins: { updater: { endpoints: ["https://example.com/latest.json"] } },
        },
      }],
      viteConfig: { host: false, port: 1420, strictPort: true, hmr: undefined },
    });
    assert.equal(result.ok, false);
    assert.ok(result.errors.length >= 5);
  });
});

describe("PROD mode (--mode prod, CLI default)", () => {
  const prodTauri = {
    productName: "Tyller",
    identifier: "io.github.mahdyarief.tyller",
    build: { devUrl: "http://127.0.0.1:1420" },
    bundle: { createUpdaterArtifacts: false },
    plugins: { updater: { endpoints: [] } },
  };
  const prodViteObject = { host: "127.0.0.1", port: 1420, strictPort: true, hmr: { protocol: "ws", host: "127.0.0.1", port: 1421 } };
  const prodViteText = `server: { host: "127.0.0.1", port: 1420, strictPort: true, hmr: { protocol: "ws", host: "127.0.0.1", port: 1421 } }`;

  test("production Tauri config passes in prod mode and fails in dev mode", () => {
    assert.deepEqual(validateTauriConfig(prodTauri, { mode: "prod" }), []);
    assert.ok(validateTauriConfig(prodTauri).length > 0);
  });
  test("production Vite passes in prod mode and fails in dev mode", () => {
    assert.deepEqual(validateViteConfig(prodViteObject, { mode: "prod" }), []);
    assert.ok(validateViteConfig(prodViteObject).length > 0);
    assert.deepEqual(validateViteConfigText(prodViteText, { mode: "prod" }), []);
    assert.ok(validateViteConfigText(prodViteText).length > 0);
  });
  test("combined prod profile passes", () => {
    const r = validateProfile({ mode: "prod", tauriConfigs: [{ config: prodTauri }], viteConfig: prodViteObject });
    assert.equal(r.ok, true);
    assert.deepEqual(r.errors, []);
  });
  test("dev ports 1520/1521 are rejected in prod mode", () => {
    assert.ok(validateTauriConfig({ ...prodTauri, build: { devUrl: "http://127.0.0.1:1520" } }, { mode: "prod" }).length > 0);
    assert.ok(validateViteConfig({ ...prodViteObject, port: 1520 }, { mode: "prod" }).length > 0);
  });
  test("unknown mode fails closed", () => {
    assert.equal(validateProfile({ mode: "wat", tauriConfigs: [{ config: prodTauri }] }).ok, false);
  });
});
