import { commands } from "@/core/commands";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import {
  buildGraph,
  EXPORT_FILENAME,
  type ImportGraph,
  joinPath,
  toMermaid,
} from "./graph";
import {
  EMPTY_CONFIG,
  isIgnored,
  parseTsConfig,
  type TsConfig,
} from "./parser";

export type ImportGraphPanelProps = {
  root: string;
  onOpen: (path: string) => void;
};

export const SOURCE_GLOB = "**/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}";
export const MAX_FILES = 2000;
const MAX_VISIBLE_NODES = 300;
const READ_CONCURRENCY = 8;

export default function ImportGraphPanel(props: ImportGraphPanelProps) {
  const [graph, setGraph] = createSignal<ImportGraph | null>(null);
  const [selected, setSelected] = createSignal("");
  const [query, setQuery] = createSignal("");
  const [error, setError] = createSignal("");
  const [notice, setNotice] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [exporting, setExporting] = createSignal(false);
  const [truncated, setTruncated] = createSignal(false);
  const [skipped, setSkipped] = createSignal(0);
  const [elapsedMs, setElapsedMs] = createSignal(0);
  let revision = 0;
  onCleanup(() => {
    revision++;
  });

  const focusNode = createMemo(() => {
    const current = graph();
    if (!current) return null;
    const rel = selected();
    return current.nodes.find((node) => node.rel === rel) ?? null;
  });
  const matches = createMemo(() => {
    const current = graph();
    if (!current) return [];
    const needle = query().trim().toLowerCase();
    return needle
      ? current.nodes.filter((node) => node.rel.toLowerCase().includes(needle))
      : current.nodes;
  });

  async function loadConfig(root: string, id: number): Promise<TsConfig> {
    for (const name of ["tsconfig.json", "jsconfig.json"]) {
      try {
        const result = await commands.fsReadFile(
          joinPath(root, name),
          null,
          null,
        );
        if (id !== revision) return EMPTY_CONFIG;
        if (result.kind === "text") {
          const config = parseTsConfig(result.content);
          if (config) return config;
        }
      } catch {
        if (id !== revision) return EMPTY_CONFIG;
      }
    }
    return EMPTY_CONFIG;
  }

  async function load(root: string) {
    const id = ++revision;
    setGraph(null);
    setSelected("");
    setError("");
    setNotice("");
    setTruncated(false);
    setSkipped(0);
    setElapsedMs(0);
    setBusy(!!root);
    if (!root) return;
    const started = performance.now();
    try {
      const glob = await commands.fsGlob(SOURCE_GLOB, root, MAX_FILES, null);
      if (id !== revision) return;
      const rels = glob.hits.map((hit) => hit.rel.replace(/\\/g, "/"));
      const included = rels.filter((rel) => !isIgnored(rel));
      const config = await loadConfig(root, id);
      if (id !== revision) return;
      const files: { rel: string; content: string }[] = [];
      let next = 0;
      let failed = 0;
      async function worker() {
        while (next < included.length && id === revision) {
          const rel = included[next++];
          try {
            const result = await commands.fsReadFile(
              joinPath(root, rel),
              null,
              null,
            );
            if (id !== revision) return;
            if (result.kind === "text") {
              files.push({ rel, content: result.content });
            } else {
              failed++;
            }
          } catch {
            if (id !== revision) return;
            failed++;
          }
        }
      }
      await Promise.all(
        Array.from(
          { length: Math.min(READ_CONCURRENCY, included.length) },
          () => worker(),
        ),
      );
      if (id !== revision) return;
      const built = buildGraph(files, config, rels.length - included.length);
      setTruncated(glob.truncated);
      setSkipped(failed);
      setGraph(built);
      setElapsedMs(Math.round(performance.now() - started));
      if (built.nodes.length) setSelected(built.nodes[0].rel);
    } catch (e) {
      if (id === revision) setError(String(e));
    } finally {
      if (id === revision) setBusy(false);
    }
  }

  createEffect(
    () => props.root,
    (root) => {
      setQuery("");
      void load(root);
    },
  );

  function open(rel: string) {
    setSelected(rel);
    setNotice("");
    props.onOpen(joinPath(props.root, rel));
  }

  async function exportMmd() {
    const current = graph();
    const root = props.root;
    if (!current || !root || exporting()) return;
    const path = joinPath(root, EXPORT_FILENAME);
    setExporting(true);
    setError("");
    setNotice("");
    try {
      await commands.fsCreateFile(path, null);
      await commands.fsWriteFile(path, toMermaid(current), null, null);
      if (props.root === root) setNotice(`Exported ${path}`);
    } catch (e) {
      if (props.root === root) {
        setError(`Export refused without overwriting: ${String(e)}`);
      }
    } finally {
      if (props.root === root) setExporting(false);
    }
  }

  const input =
    "h-7 w-full min-w-0 rounded-md border border-koma-border bg-koma-bg px-2 text-xs focus-visible:outline-koma-accent";
  return (
    <section
      aria-label="Import graph"
      class="flex h-full flex-col text-xs text-koma-fg"
    >
      <div class="flex h-9 shrink-0 items-center gap-1 border-b border-koma-border px-2">
        <h2 class="mr-auto">Import graph</h2>
        <button
          type="button"
          title="Export Mermaid without overwriting"
          class="rounded-md px-2 py-0.5 hover:bg-koma-hover disabled:opacity-50"
          disabled={!graph() || !props.root || exporting()}
          onClick={() => void exportMmd()}
        >
          Export .mmd
        </button>
        <button
          type="button"
          aria-label="Refresh import graph"
          title="Refresh import graph"
          class="size-7 rounded-md text-base hover:bg-koma-hover"
          disabled={busy()}
          onClick={() => void load(props.root)}
        >
          ↻
        </button>
      </div>
      <div class="space-y-1 border-b border-koma-border p-2">
        <Show when={graph()}>
          {(current) => (
            <p class="text-koma-dim" role="status" aria-label="Analysis limits">
              {current().nodes.length} files · {current().edges.length} edges ·{" "}
              {current().cycles.length} cycles · {current().external} external ·{" "}
              {current().unresolved} unresolved · {skipped()} skipped ·{" "}
              {elapsedMs()} ms. Ignored: node_modules, dist, build, hidden.
              <Show when={current().dynamicUnresolved}>
                {" "}
                Non-literal dynamic imports: {current().dynamicUnresolved}.
              </Show>
              <Show when={truncated()}>
                {" "}
                Showing the first {MAX_FILES} files only.
              </Show>
            </p>
          )}
        </Show>
        <input
          type="search"
          aria-label="Search files in import graph"
          placeholder="Search files…"
          class={input}
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
        />
        <Show when={notice()}>
          <p role="status" class="break-words text-koma-dim">
            {notice()}
          </p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="break-words text-destructive">
            {error()}
          </p>
        </Show>
      </div>
      <div class="grid min-h-0 flex-1 grid-cols-2">
        <div class="min-h-0 overflow-auto border-r border-koma-border">
          <Show
            when={matches().length}
            fallback={
              <p class="px-2 text-koma-dim">
                {busy()
                  ? "Analyzing…"
                  : !props.root
                    ? "Open a workspace first."
                    : graph()?.nodes.length
                      ? "No matching files."
                      : "No TS/JS files found."}
              </p>
            }
          >
            <For each={matches().slice(0, MAX_VISIBLE_NODES)}>
              {(node) => (
                <button
                  type="button"
                  title={node.rel}
                  class={[
                    "block h-7 w-full truncate px-2 text-left hover:bg-koma-hover",
                    { "bg-koma-hover": selected() === node.rel },
                  ]}
                  onClick={() => open(node.rel)}
                >
                  {node.rel}
                </button>
              )}
            </For>
            <Show when={matches().length > MAX_VISIBLE_NODES}>
              <p class="px-2 py-1 text-koma-dim">
                Refine the search to see more than {MAX_VISIBLE_NODES} files.
              </p>
            </Show>
          </Show>
        </div>
        <div class="min-h-0 overflow-auto p-2">
          <Show
            when={focusNode()}
            fallback={<p class="text-koma-dim">Select a file node.</p>}
          >
            {(node) => (
              <div class="space-y-3">
                <div>
                  <h3 class="break-words font-medium" title={node().rel}>
                    {node().rel}
                  </h3>
                  <button
                    type="button"
                    class="text-koma-accent hover:underline"
                    onClick={() => open(node().rel)}
                  >
                    Open file
                  </button>
                </div>
                <div>
                  <h4>Imports ({node().imports.length})</h4>
                  <Show
                    when={node().imports.length}
                    fallback={<p class="text-koma-dim">None</p>}
                  >
                    <For each={node().imports}>
                      {(rel) => (
                        <button
                          type="button"
                          class="block h-6 w-full truncate text-left hover:bg-koma-hover"
                          onClick={() => open(rel)}
                        >
                          {rel}
                        </button>
                      )}
                    </For>
                  </Show>
                </div>
                <div>
                  <h4>Imported by ({node().importedBy.length})</h4>
                  <Show
                    when={node().importedBy.length}
                    fallback={<p class="text-koma-dim">None</p>}
                  >
                    <For each={node().importedBy}>
                      {(rel) => (
                        <button
                          type="button"
                          class="block h-6 w-full truncate text-left hover:bg-koma-hover"
                          onClick={() => open(rel)}
                        >
                          {rel}
                        </button>
                      )}
                    </For>
                  </Show>
                </div>
                <Show when={graph()?.cycles.length}>
                  <p class="text-koma-dim">
                    Cycles:{" "}
                    {graph()
                      ?.cycles.map((cycle) => cycle.join(" ↔ "))
                      .join("; ")}
                  </p>
                </Show>
              </div>
            )}
          </Show>
        </div>
      </div>
    </section>
  );
}
