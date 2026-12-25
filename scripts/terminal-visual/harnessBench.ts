// ?bench=spinner|rewrite|stream&ticks=N measures main-thread time per frame
// by driving prepareFrame and encode directly (no scheduler), after a warm-up.
export async function runBench(options: {
  benchKind: string;
  number: (key: string, fallback: number) => number;
  surface: {
    diagnostics(): unknown;
    encode(pass: GPURenderPassEncoder, resources: unknown): void;
    prepareFrame(resources: unknown): boolean;
  };
  write: (text: string) => void;
}): Promise<void> {
  const { benchKind, number, surface, write } = options;
  const runtimeModule = await import("@/features/terminal/ghostty/gpu/WebGpuTerminalRuntime");
  const runtime = await runtimeModule.getWebGpuTerminalRuntime();
  const resources = runtime.resources();
  // The scheduler must not render concurrently with the measured calls.
  window.requestAnimationFrame = () => 0;
  const ticks = number("ticks", 300);
  const warmup = 40;
  const rows = (surface.diagnostics() as unknown as { rows: number }).rows;
  const colorize = (text: string, color: number) => `\x1b[38;5;${color}m${text}\x1b[0m`;
  const dynamic = (tick: number): string => {
    const spinner = "|/-\\"[tick % 4];
    let out = "";
    for (let row = 4; row < rows; row += 1) {
      const body =
        row === 4
          ? `${spinner} Working (${tick}s)  esc to interrupt`
          : `${colorize("•", 70 + (row % 6))} step ${row} of ${rows}: reading files, analyzing λ 日本語 and writing output ${"=".repeat(20 + (row % 7))}`;
      out += `\x1b[${row + 1};1H\x1b[2K${body}`;
    }
    return out;
  };
  const content = (tick: number): string => {
    if (benchKind === "stream") {
      return `${colorize(`token ${tick}`, 33 + (tick % 8))} lorem ipsum dolor sit amet consectetur adipiscing elit ${tick} ${"x".repeat(tick % 40)}\r\n`;
    }
    if (benchKind === "rewrite") return dynamic(0);
    return dynamic(tick);
  };
  // The window canvas is not involved: panes draw into an offscreen target of their own size.
  const rect = (surface.diagnostics() as unknown as {
    viewport: { x: number; y: number; width: number; height: number };
  }).viewport;
  const target = resources.device.createTexture({
    size: [rect.x + rect.width, rect.y + rect.height],
    format: resources.format,
    usage: GPUTextureUsage.RENDER_ATTACHMENT,
  });
  const targetView = target.createView();
  const drawPane = (): GPUCommandBuffer => {
    const commands = resources.device.createCommandEncoder();
    const pass = commands.beginRenderPass({
      colorAttachments: [
        { view: targetView, loadOp: "clear", storeOp: "store", clearValue: { r: 0, g: 0, b: 0, a: 1 } },
      ],
    });
    pass.setViewport(rect.x, rect.y, rect.width, rect.height, 0, 1);
    pass.setScissorRect(rect.x, rect.y, rect.width, rect.height);
    surface.encode(pass, resources);
    pass.end();
    return commands.finish();
  };
  // performance.now() is coarsened to 0.1 ms, so time batches of ticks.
  const BATCH = 10;
  const tickTimes: number[] = [];
  let drawn = 0;
  for (let batch = 0; batch < (ticks + warmup) / BATCH; batch += 1) {
    const measured = batch * BATCH >= warmup;
    const t0 = performance.now();
    for (let index = 0; index < BATCH; index += 1) {
      const tick = batch * BATCH + index;
      write(content(tick));
      if (surface.prepareFrame(resources)) {
        resources.device.queue.submit([drawPane()]);
        if (measured) drawn += 1;
      }
    }
    const elapsed = performance.now() - t0;
    if (measured) tickTimes.push(elapsed / BATCH);
    await resources.device.queue.onSubmittedWorkDone();
  }
  const stats = (values: number[]) => {
    const sorted = [...values].sort((a, b) => a - b);
    const sum = values.reduce((total, value) => total + value, 0);
    return {
      mean: +(sum / values.length).toFixed(4),
      p50: +sorted[Math.floor(sorted.length * 0.5)].toFixed(4),
      p95: +sorted[Math.floor(sorted.length * 0.95)].toFixed(4),
      max: +sorted[sorted.length - 1].toFixed(4),
    };
  };
  (window as unknown as { __bench: unknown }).__bench = {
    kind: benchKind,
    ticks,
    drawn,
    perTickMs: stats(tickTimes),
    cells: (surface.diagnostics() as unknown as { cols: number }).cols * rows,
    diagnostics: surface.diagnostics(),
  };
  document.title = "bench done";
}
