import { type GcKind, macrotask, native } from "./workload-types";

// ---------------------------------------------------------------------------------------------
// Optional canvas lifecycle instrumentation (lab-only; patches DOM/WebGPU prototypes)
// ---------------------------------------------------------------------------------------------

export const canvasStats = {
  instrumented: false,
  canvasCreated: 0,
  canvasFinalized: 0,
  contextCreated: 0,
  contextFinalized: 0,
  configure: 0,
  unconfigure: 0,
  textureAcquired: 0,
  textureFinalized: 0,
};

export function installCanvasInstrumentation(): void {
  if (typeof FinalizationRegistry !== "function") return;
  canvasStats.instrumented = true;
  const canvases = new FinalizationRegistry(() => canvasStats.canvasFinalized++);
  const contexts = new FinalizationRegistry(() => canvasStats.contextFinalized++);
  const textures = new FinalizationRegistry(() => canvasStats.textureFinalized++);
  const createElement = document.createElement.bind(document);
  document.createElement = ((tag: string, options?: ElementCreationOptions) => {
    const element = createElement(tag, options);
    if (tag.toLowerCase() === "canvas") {
      canvasStats.canvasCreated++;
      canvases.register(element, 0);
    }
    return element;
  }) as typeof document.createElement;
  const seenContexts = new WeakSet<object>();
  const getContext = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (
    this: HTMLCanvasElement,
    // biome-ignore lint/suspicious/noExplicitAny: forwarding overloaded arguments
    ...args: any[]
  ) {
    // biome-ignore lint/suspicious/noExplicitAny: forwarding overloaded arguments
    const context = (getContext as any).apply(this, args);
    if (context && args[0] === "webgpu" && !seenContexts.has(context)) {
      seenContexts.add(context);
      canvasStats.contextCreated++;
      contexts.register(context, 0);
    }
    return context;
    // biome-ignore lint/suspicious/noExplicitAny: forwarding overloaded arguments
  } as any;
  // biome-ignore lint/suspicious/noExplicitAny: GPUCanvasContext is not in every lib.dom
  const prototype = (window as any).GPUCanvasContext?.prototype;
  if (!prototype) return;
  const seenTextures = new WeakSet<object>();
  const wrap = (name: string, before: (result: unknown) => void) => {
    const original = prototype[name];
    // biome-ignore lint/suspicious/noExplicitAny: forwarding arguments
    prototype[name] = function (this: unknown, ...args: any[]) {
      const result = original.apply(this, args);
      before(result);
      return result;
    };
  };
  wrap("configure", () => canvasStats.configure++);
  wrap("unconfigure", () => canvasStats.unconfigure++);
  wrap("getCurrentTexture", (texture) => {
    if (!texture || seenTextures.has(texture as object)) return;
    seenTextures.add(texture as object);
    canvasStats.textureAcquired++;
    textures.register(texture as object, 0);
  });
}

/** Ask the JS engine to collect, then wait for finalizers. Lab-only; used by --force-gc. */
async function allocateGarbage(): Promise<{ chunks: number; objects: number }> {
  let objects = 0;
  let chunks = 0;
  for (let round = 0; round < 6; round++) {
    // External (ArrayBuffer) memory pressure reaches the collector's allocation heuristics.
    for (let index = 0; index < 4; index++) {
      const buffer = new Uint8Array(64 * 1024 * 1024);
      buffer[0] = index;
      chunks++;
      await macrotask();
    }
    // Plain object churn promotes and then drops a large young/old generation.
    let churn: object[] | null = Array.from({ length: 400_000 }, (_, i) => ({ i, text: `g${i}` }));
    objects += churn.length;
    churn = null;
    await macrotask();
  }
  return { chunks, objects };
}

export async function attemptGc(kind: GcKind, settleMs = 1500) {
  const before = { ...canvasStats };
  const result: {
    kind: GcKind;
    privateGc: unknown;
    allocated: unknown;
    canvasFinalizedDelta: number;
    contextFinalizedDelta: number;
    textureFinalizedDelta: number;
    domCanvases: number;
  } = {
    kind,
    privateGc: null,
    allocated: null,
    canvasFinalizedDelta: 0,
    contextFinalizedDelta: 0,
    textureFinalizedDelta: 0,
    domCanvases: 0,
  };
  if (kind === "private" || kind === "both") result.privateGc = await native("gc");
  if (kind === "alloc" || kind === "both") result.allocated = await allocateGarbage();
  await native("sleep", { ms: settleMs });
  result.canvasFinalizedDelta = canvasStats.canvasFinalized - before.canvasFinalized;
  result.contextFinalizedDelta = canvasStats.contextFinalized - before.contextFinalized;
  result.textureFinalizedDelta = canvasStats.textureFinalized - before.textureFinalized;
  result.domCanvases = document.querySelectorAll("canvas").length;
  return result;
}
