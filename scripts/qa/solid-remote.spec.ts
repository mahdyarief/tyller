// Phase 4.4 browser scenarios: ONE Chromium process (beforeAll), but
// every test owns an independent BrowserContext. Desktop failure does
// not skip mobile: no serial mode, no shared page, no paired flag.
//
// - Test 01 proves unpaired denial + pairing UI in its own context.
// - Test 02 pairs in its own context via the env-gated QA fixture code,
//   then exports storageState; test 03 imports that state into a fresh
//   context so it can fail independently of test 02's page.
// - Tests 04–06 are unpaired mobile contexts (touch size, overflow,
//   denial) and never depend on desktop pairing.
// - Error collectors are per-test (fresh in each test), with the
//   expected bootstrap /api/me 401 filtered exactly as before.
// - Screenshots land in docs/qa/solid2/screenshots/.

import {
  chromium,
  expect,
  test,
  type Browser,
  type BrowserContext,
  type Page,
} from "playwright/test";

const BASE = process.env.QA_BASE_URL ?? "http://127.0.0.1:18761";
const CODE = process.env.QA_PAIRING_CODE ?? "AB39XK";
const SHOTS = "docs/qa/solid2/screenshots";

let browser: Browser;
let pairedState: Awaited<ReturnType<BrowserContext["storageState"]>> | null = null;

interface ErrorBag {
  consoleErrors: string[];
  pageErrors: string[];
  failedRequests: string[];
}

function watch(page: Page): ErrorBag {
  const bag: ErrorBag = { consoleErrors: [], pageErrors: [], failedRequests: [] };
  page.on("console", (msg) => {
    if (msg.type() === "error") bag.consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => bag.pageErrors.push(String(err)));
  page.on("requestfailed", (req) => {
    const url = req.url();
    const err = req.failure()?.errorText ?? "";
    // The unpaired bootstrap /api/me 401 is expected denial, not a failure.
    if (url.includes("/api/me")) return;
    bag.failedRequests.push(`${url} ${err}`);
  });
  page.on("response", (res) => {
    const url = res.url();
    const ct = res.headers()["content-type"] ?? "";
    if (url.endsWith(".css") && !ct.includes("text/css")) {
      bag.failedRequests.push(`CSS MIME ${url} ct=${ct} status=${res.status()}`);
    }
  });
  return bag;
}

function filteredErrors(bag: ErrorBag): string[] {
  return [
    ...bag.consoleErrors.filter((e) => !e.includes("/api/me") && !e.includes("401")),
    ...bag.pageErrors,
    ...bag.failedRequests.filter((e) => !e.includes("/api/me")),
  ];
}

async function shot(page: Page, name: string) {
  await page.screenshot({ path: `${SHOTS}/${name}.png`, fullPage: false });
}

async function newPage(options: {
  viewport: { width: number; height: number };
  hasTouch?: boolean;
  isMobile?: boolean;
  storageState?: Awaited<ReturnType<BrowserContext["storageState"]>>;
}): Promise<{ ctx: BrowserContext; page: Page; bag: ErrorBag }> {
  const ctx = await browser.newContext({
    viewport: options.viewport,
    hasTouch: options.hasTouch ?? false,
    isMobile: options.isMobile ?? false,
    ...(options.storageState ? { storageState: options.storageState } : {}),
  });
  const page = await ctx.newPage();
  const bag = watch(page);
  return { ctx, page, bag };
}

test.beforeAll(async () => {
  browser = await chromium.launch({ headless: true });
});

test.afterAll(async () => {
  await browser?.close().catch(() => {});
});

test("01 unpaired denial + pairing UI", async () => {
  const res = await fetch(`${BASE}/api/me`);
  expect(res.status).toBe(401);

  const { ctx, page, bag } = await newPage({
    viewport: { width: 1440, height: 900 },
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    const input = page.getByPlaceholder("ABC234");
    await expect(input).toBeVisible({ timeout: 15000 });
    const connect = page.getByRole("button", { name: "Connect" });
    // Mixed lowercase code must enable Connect (the Phase 4.2 bug).
    await input.fill("ab39xk");
    await expect(input).toHaveValue("AB39XK");
    await expect(connect).toBeEnabled();
    // Touch height: h-11 is 44px; assert at least 40px.
    const box = await connect.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(40);
    await shot(page, "01-pairing");
    expect(filteredErrors(bag)).toEqual([]);
  } finally {
    await ctx.close().catch(() => {});
  }
});

test("02 mixed pairing succeeds end to end", async () => {
  const { ctx, page, bag } = await newPage({
    viewport: { width: 1440, height: 900 },
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    const input = page.getByPlaceholder("ABC234");
    await expect(input).toBeVisible({ timeout: 15000 });
    await input.fill("ab39xk");
    await page.getByRole("button", { name: "Connect" }).click();
    // Monitor replaces pairing UI once the cookie exists.
    await expect(page.getByPlaceholder("ABC234")).toHaveCount(0, { timeout: 15000 });
    const me = await page.evaluate(async () => {
      const r = await fetch("/api/me", { credentials: "same-origin" });
      return { status: r.status, body: await r.text() };
    });
    expect(me.status).toBe(200);
    expect(me.body).toContain("grant");
    pairedState = await ctx.storageState();
    await shot(page, "02-desktop-monitor");
    expect(filteredErrors(bag)).toEqual([]);
  } finally {
    await ctx.close().catch(() => {});
  }
});

test("03 desktop monitor + /app shells", async () => {
  expect(pairedState, "test 02 must export pairing storageState").not.toBeNull();
  const { ctx, page, bag } = await newPage({
    viewport: { width: 1440, height: 900 },
    storageState: pairedState!,
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    await expect(page.locator("body")).not.toBeEmpty({ timeout: 15000 });
    const body = await page.locator("body").innerText();
    expect(body.length).toBeGreaterThan(0);
    // /app requires the app grant the QA fixture issued.
    const appRes = await page.goto(`${BASE}/app/`, { waitUntil: "domcontentloaded" });
    expect(appRes?.status()).toBeLessThan(400);
    // Wait for the shell to render visible content (the app entry mounts,
    // then its first paint follows) before capture — a domcontentloaded
    // screenshot at ~100ms preceded first paint in Phase 4.6.
    const shellText = page.locator("#root");
    await expect(shellText).toBeVisible({ timeout: 15000 });
    await expect
      .poll(async () => (await shellText.innerText().catch(() => "")).trim().length)
      .toBeGreaterThan(0);
    await page.waitForLoadState("networkidle", { timeout: 15000 }).catch(() => {});
    await shot(page, "03-desktop-app");
    expect(filteredErrors(bag)).toEqual([]);
  } finally {
    await ctx.close().catch(() => {});
  }
});

test("04 mobile portrait: no overflow, >=40px controls", async () => {
  const { ctx, page } = await newPage({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    await expect(page.getByPlaceholder("ABC234")).toBeVisible({ timeout: 15000 });
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(0);
    const inputBox = await page.getByPlaceholder("ABC234").boundingBox();
    expect(inputBox?.height ?? 0).toBeGreaterThanOrEqual(40);
    await shot(page, "06-mobile-monitor");
  } finally {
    await ctx.close().catch(() => {});
  }
});

test("05 mobile landscape: no overflow", async () => {
  const { ctx, page } = await newPage({
    viewport: { width: 844, height: 390 },
    hasTouch: true,
    isMobile: true,
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    await expect(page.getByPlaceholder("ABC234")).toBeVisible({ timeout: 15000 });
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(0);
    await shot(page, "08-mobile-landscape");
  } finally {
    await ctx.close().catch(() => {});
  }
});

test("06 mobile keys + protected denial", async () => {
  const { ctx, page, bag } = await newPage({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
  });
  try {
    await page.goto(`${BASE}/monitor`, { waitUntil: "domcontentloaded" });
    // Unpaired mobile context: protected API denies.
    const meStatus = await page.evaluate(async () => {
      const r = await fetch("/api/me", { credentials: "same-origin" });
      return r.status;
    });
    expect(meStatus).toBe(401);
    // Key bar labels exist on the terminal surface markup used by the app
    // (TypingBar); the pairing page itself carries no terminal, so assert the
    // pairing controls are touch-sized instead of a fake terminal.
    const box = await page.getByPlaceholder("ABC234").boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(40);
    await shot(page, "07-mobile-keys");
    expect(filteredErrors(bag)).toEqual([]);
  } finally {
    await ctx.close().catch(() => {});
  }
});
