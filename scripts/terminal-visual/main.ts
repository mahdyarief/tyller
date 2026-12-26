/*
 * Standalone renderer harness: draws a fixed test pattern through the real
 * WebGPU surface and the real Ghostty model, and can read the presented canvas
 * back as exact RGBA. The same page runs against any source tree
 * (TYLLER_VISUAL_SOURCE_ROOT), which is how two renderer versions are compared.
 * See README.md for the query parameters and workflow.
 */
import "@/app/styles/fonts.css";
import { runBench } from "./harness-bench";
import { captureFrame, installHarnessHooks, post, readback } from "./harness-hooks";
import { PALETTE, pack, pattern, theme } from "./harness-pattern";

const params = new URLSearchParams(location.search);
installHarnessHooks(params);

const [
  { getGhosttyCoreRuntime },
  { WebGpuTerminalSurface },
  terminalVisuals,
  fonts,
] = await Promise.all([
  import("@/features/terminal/ghostty/GhosttyCoreRuntime"),
  import("@/features/terminal/ghostty/gpu/WebGpuTerminalSurface"),
  import("@/features/terminal/ghostty/gpu/terminalVisuals"),
  import("@/core/fonts"),
]);

// Progress marker for debugging a page that never becomes ready.
const stage = (name: string) => {
  (window as unknown as { __stage: string }).__stage = name;
};
const host = document.querySelector("#host") as HTMLElement;
const info = document.querySelector("#info") as HTMLElement;
const number = (key: string, fallback: number) => {
  const value = Number(params.get(key));
  return params.has(key) && Number.isFinite(value) ? value : fallback;
};
const stageElement = document.querySelector("#stage") as HTMLElement;
stageElement.style.setProperty("--area-width", `${number("aw", 1600)}px`);
stageElement.style.setProperty("--area-height", `${number("ah", 1000)}px`);
host.style.setProperty("--host-width", `${number("w", 1000)}px`);
host.style.setProperty("--host-height", `${number("h", 640)}px`);
host.style.setProperty("--host-left", `${number("left", 0)}px`);
host.style.setProperty("--host-top", `${number("top", 0)}px`);

const font = {
  family: params.get("ff") ?? fonts.resolveFontFamily(""),
  size: number("fs", 14),
  lineHeight: number("lh", 1.2),
  letterSpacing: number("ls", 0),
  weight: "400",
};

stage("fonts");
await fonts.ensureMonoFontsLoaded();
await document.fonts.ready;
stage("measure");
const metrics = await terminalVisuals.measureTerminalFont(font);
stage("model");
const core = getGhosttyCoreRuntime();
const model = await core.createModel({
  leafId: 1,
  backend: "ghostty-webgpu",
  cols: 100,
  rows: 30,
  config: {
    scrollbackLimit: 2000,
    fgColor: pack(theme.foreground),
    bgColor: pack(theme.background),
    cursorColor: pack(theme.cursor),
    palette: PALETTE.map(pack),
    cursorStyle: (params.get("cursor") as "block" | "bar" | "underline") ?? "block",
    cursorBlink: params.get("blink") === "1",
  },
});
stage("surface");
const surfaceOptions = {
  model,
  metrics,
  theme: theme as never,
  cursorBlink: params.get("blink") === "1",
  cursorStyle: (params.get("cursor") as "block" | "bar" | "underline") ?? "block",
  onResize: () => {},
  onError: (error: Error) => {
    info.textContent = `error: ${error.message}`;
    console.error(error);
  },
};
async function createSurface(kind: string) {
  if (kind === "webgl") {
    const { WebGlTerminalSurface } = await import(
      "@/features/terminal/ghostty/webgl/WebGlTerminalSurface"
    );
    return new WebGlTerminalSurface(surfaceOptions) as unknown as Awaited<
      ReturnType<typeof WebGpuTerminalSurface.create>
    >;
  }
  return WebGpuTerminalSurface.create(surfaceOptions);
}
let surfaceKind = params.get("renderer") ?? "webgpu";
let surface = await createSurface(surfaceKind);
stage("attach");
surface.attach(host);
surface.setVisible(true);
surface.setFocused(true);
// The session rebuilds a surface's glyphs when a lazily loaded symbol face arrives
// (`TerminalFontSpec.symbols`); so does the harness.
fonts.subscribeSymbolFonts(async () => {
  const next = await terminalVisuals.measureTerminalFont({ ...font, symbols: fonts.symbolFontEpoch() });
  surface.setFontMetrics(next);
});

const encoder = new TextEncoder();
const write = (text: string) => model.write(encoder.encode(text));
const frames = (count = 2) =>
  new Promise<void>((resolve) => {
    const step = (left: number) =>
      left <= 0 ? resolve() : requestAnimationFrame(() => step(left - 1));
    step(count);
  });
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

if (params.get("stress")) {
  // Thousands of distinct glyphs, then the deterministic pattern again.
  // stress=2 waits for every page to be drawn (fills the atlas); stress=1
  // outpaces the renderer (exercises backlog shedding).
  let seed = 0;
  for (let page = 0; page < 10; page += 1) {
    let text = "\x1b[H";
    for (let index = 0; index < 1900; index += 1) {
      text += String.fromCodePoint(0x4e00 + seed++);
    }
    write(text);
    if (params.get("stress") === "2") await settle();
    else await sleep(120);
  }
  write("\x1b[2J\x1b[H");
}
const patternName = params.get("pattern") ?? "full";
const glyphPatterns = ["colors", "icons", "cursor"];
const glyphPattern = glyphPatterns.includes(patternName) ? await import("./glyph-pattern") : null;
let glyphCases: unknown = null;
if (patternName === "sprites") {
  const sprites = await import("./sprite-pattern");
  write(sprites.spriteAnsi());
} else if (glyphPattern) {
  if (patternName === "colors") {
    const built = glyphPattern.colorsPattern(PALETTE as never);
    glyphCases = built.cases;
    write(`\x1b[?25l${built.ansi}`);
  } else if (patternName === "icons") {
    // The last-column rows need the grid the fit settles on, not the model's initial one.
    await frames(6);
    const built = glyphPattern.iconsPattern((surface.diagnostics() as unknown as { cols: number }).cols);
    glyphCases = built;
    // Mode 2027 clusters ZWJ sequences, flags and skin tones into one two-cell grapheme.
    write(`\x1b[?25l\x1b[?2027h${built.ansi}`);
  } else {
    write(glyphPattern.cursorPattern());
    const target =
      glyphPattern.CURSOR_TARGETS[(params.get("cursorAt") ?? "letter") as "letter" | "wide" | "colored" | "flame"];
    glyphCases = target;
    write(`\x1b[${target.row + 1};${target.col + 1}H`);
  }
} else if (patternName !== "empty") write(pattern(font.size));
const selectSpec = params.get("select");
const searchTerm = params.get("search");

stage("settle");
// A glob, because a revision without lazily loaded glyph code must still load.
const lazyGlyphs = Object.values(
  import.meta.glob("@/features/terminal/ghostty/gpu/builtin/lazyGlyphs.ts"),
)[0] as undefined | (() => Promise<{ loadLazyBuiltin(): Promise<void> }>);

async function settle(): Promise<void> {
  if (patternName === "sprites" && lazyGlyphs) {
    // Sextants, octants and legacy computing shapes draw from code that loads on first
    // use; its arrival rebuilds the atlas like the icon face's.
    await (await lazyGlyphs()).loadLazyBuiltin();
    await sleep(300);
  }
  if (patternName === "icons") {
    // The Material Design icon face loads on first use; its arrival rebuilds the atlas.
    for (let attempt = 0; attempt < 100 && fonts.extendedSymbolsPending(); attempt += 1) await sleep(50);
    await sleep(300);
  }
  for (let attempt = 0; attempt < 200; attempt += 1) {
    await frames(2);
    const pending = (surface.diagnostics() as { pendingGlyphs?: number }).pendingGlyphs ?? 0;
    if (pending === 0) break;
  }
  // The pane keeps its background over the canvas until the first GPU frame
  // completes. Animation callbacks alone can run ahead of a software adapter.
  if (surfaceKind === "webgpu" && readback.device) {
    let timer: number | undefined;
    const timeout = new Promise<never>((_, reject) => {
      timer = window.setTimeout(() => reject(new Error("WebGPU did not finish drawing within 10 seconds")), 10_000);
    });
    try {
      await Promise.race([readback.device.queue.onSubmittedWorkDone(), timeout]);
    } finally {
      window.clearTimeout(timer);
    }
  }
  await frames(2);
}

function applySelection(spec: string): void {
  const [startRow, startCol, endRow, endCol, rect] = spec.split(",").map(Number);
  model.setSelection?.({
    anchor: { line: model.bufferLineAtViewportRow(startRow), column: startCol },
    focus: { line: model.bufferLineAtViewportRow(endRow), column: endCol },
    rectangular: rect === 1,
  });
}

if (selectSpec) applySelection(selectSpec);
if (searchTerm) {
  surface.searchController().findNext(searchTerm);
  // The search engine loads on the first find (a revision before that is synchronous).
  await sleep(300);
}
await settle();

async function swapTo(kind: string): Promise<{ before: string; after: string }> {
  const before = model.renderFormat();
  const previous = surface;
  surface = await createSurface(kind);
  surfaceKind = kind;
  surface.attach(host);
  surface.setVisible(true);
  surface.setFocused(true);
  previous.dispose();
  await settle();
  return { before, after: model.renderFormat() };
}

const api = {
  get surface() {
    return surface;
  },
  swapTo,
  model,
  write,
  frames,
  sleep,
  settle,
  applySelection,
  async capture(name: string) {
    await settle();
    const result = await captureFrame({ surfaceKind, surface, theme, metrics });
    const meta = {
      name,
      width: result.width,
      height: result.height,
      dpr: window.devicePixelRatio,
      stats: surface.diagnostics(),
    };
    await post(`${name}.rgba`, result.rgba);
    await post(`${name}.json`, JSON.stringify(meta));
    return meta;
  },
  diagnostics: () => surface.diagnostics(),
  /**
   * Checks the capture of `pattern=colors|icons|cursor` (ANSI 16/256/truecolor foregrounds, private-use
   * icons, CJK and emoji staying in their cells, a block cursor over a glyph) and saves
   * `<name>.check.json`; `compare.mjs check` prints it.
   */
  async glyphCheck(name: string) {
    await settle();
    const [check, frame] = await Promise.all([import("./glyph-check"), captureFrame()]);
    const geometry = {
      cellWidth: metrics.deviceCellWidth,
      cellHeight: metrics.deviceCellHeight,
    };
    let report: Record<string, unknown>;
    if (patternName === "colors") {
      report = check.checkColors(frame, glyphCases as never, geometry, theme.background, theme.foreground);
    } else if (patternName === "icons") {
      const icons = glyphCases as { cases: never; equal: never };
      const first = check.checkIcons(frame, icons.cases, geometry, theme.background);
      const second = check.checkEqualCells(frame, icons.equal, geometry);
      report = {
        ok: first.ok && second.ok,
        checked: first.checked + second.checked,
        failures: [...first.failures, ...second.failures],
      };
    } else {
      const style = (params.get("cursor") as "block" | "bar" | "underline") ?? "block";
      const at = params.get("cursorAt") ?? "letter";
      report = check.checkCursor(
        frame,
        geometry,
        glyphCases as never,
        at === "wide" ? 2 : 1,
        style,
        {
          cursor: theme.cursor,
          cursorText: theme.cursorText,
          foreground: theme.foreground,
          background: theme.background,
        },
        at === "flame" && style === "block",
      );
    }
    const meta = {
      name,
      pattern: patternName,
      dpr: window.devicePixelRatio,
      renderer: surfaceKind,
      cell: `${geometry.cellWidth}x${geometry.cellHeight}`,
      ...report,
    };
    await post(`${name}.check.json`, JSON.stringify(meta));
    return meta;
  },
  /**
   * Resizes the terminal area and the pane host together, like dragging the window edge, and
   * fires the window `resize` event (a hidden browser pane delivers no ResizeObserver callbacks).
   */
  async resizeTo(width: number, height: number) {
    stageElement.style.setProperty("--area-width", `${width + number("left", 0)}px`);
    stageElement.style.setProperty("--area-height", `${height + number("top", 0)}px`);
    host.style.setProperty("--host-width", `${width}px`);
    host.style.setProperty("--host-height", `${height}px`);
    window.dispatchEvent(new Event("resize"));
    await frames(3);
  },
  /** What the native live-resize notification does on macOS. */
  async gesture(active: boolean) {
    const module = await import("@/core/terminalResizeGesture");
    module.setNativeLiveResize(active);
    await frames(2);
  },
  /**
   * `pattern=sprites` only: measures line continuity across cell boundaries and,
   * when the revision has the procedural glyph generator, compares the frame
   * with the one it predicts. Saves `<name>.check.json`.
   */
  async spriteCheck(name: string) {
    await settle();
    const [sprites, check, frame] = await Promise.all([
      import("./sprite-pattern"),
      import("./sprite-check"),
      captureFrame(),
    ]);
    const geometry = {
      cellWidth: metrics.deviceCellWidth,
      cellHeight: metrics.deviceCellHeight,
    };
    const rows = sprites.spriteRows();
    const report: Record<string, unknown> = {
      name,
      dpr: window.devicePixelRatio,
      renderer: surfaceKind,
      cell: `${geometry.cellWidth}x${geometry.cellHeight}`,
      seams: check.checkSeams(frame, rows, geometry),
    };
    // A glob, because a revision without the generator must still load.
    const loadBuiltin = Object.values(
      import.meta.glob("@/features/terminal/ghostty/gpu/builtinGlyphs.ts"),
    )[0] as undefined | (() => Promise<Record<string, any>>);
    if (loadBuiltin) {
      const builtin = await loadBuiltin();
      const renderer = new builtin.BuiltinGlyphRenderer(
        builtin.builtinGlyphSpec(metrics),
      );
      report.thickness = renderer.spec.thickness;
      report.expected = check.checkExpected(frame, rows, geometry, (codepoint) =>
        renderer.render(codepoint),
      );
    } else {
      report.expected = null; // this revision draws these glyphs from the font
    }
    await post(`${name}.check.json`, JSON.stringify(report, null, 2));
    return report;
  },
  async runtime() {
    const module = await import("@/features/terminal/ghostty/gpu/WebGpuTerminalRuntime");
    return module.webGpuTerminalRuntimeDiagnostics();
  },
};
(window as unknown as { harness: typeof api }).harness = api;
const stats = surface.diagnostics() as unknown as Record<string, number>;
info.textContent = `dpr ${window.devicePixelRatio}  ${stats.cols}x${stats.rows}  cell ${stats.deviceCellWidth ?? "?"}x${stats.deviceCellHeight ?? "?"} dev px`;
document.title = "harness ready";
const autoCapture = params.get("capture");
if (autoCapture) {
  await api.capture(autoCapture);
  if (patternName === "sprites") {
    (window as unknown as { __spriteCheck: unknown }).__spriteCheck =
      await api.spriteCheck(autoCapture);
  }
  if (glyphPattern) {
    (window as unknown as { __glyphCheck: unknown }).__glyphCheck =
      await api.glyphCheck(autoCapture);
  }
  document.title = `captured ${autoCapture}`;
}

const benchKind = params.get("bench");
if (benchKind) {
  await runBench({ benchKind, number, surface, write });
}
