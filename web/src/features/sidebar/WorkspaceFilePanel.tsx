import { commands, type WorkspaceEnv } from "@/core/commands";
import { commands as editor } from "@/core/editorBindings";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";

export function workspaceFileName(input: string, extensions: RegExp, suffix: string) {
  const stem = input.trim().replace(extensions, "").trim();
  return !stem ||
    stem.includes("..") ||
    /[\\/:*?"<>|]/.test(stem) ||
    Array.from(stem).some((ch) => ch.charCodeAt(0) < 32)
    ? null
    : stem + suffix;
}

export type WorkspaceFilePanelProps = {
  root: string;
  workspace: WorkspaceEnv | null;
  onOpen(path: string): void;
};

type FileFormat = {
  title: string;
  singular: string;
  placeholder: string;
  empty: string;
  glob: string;
  filename(input: string): string | null;
  starter(filename: string): string;
  watch?(root: string, workspace: WorkspaceEnv | null, reload: () => void): () => void;
};

export default function WorkspaceFilePanel(
  props: WorkspaceFilePanelProps & { format: FileFormat },
) {
  const format = props.format;
  const plural = format.title.toLowerCase();
  const [files, setFiles] = createSignal<string[]>([]);
  const [query, setQuery] = createSignal("");
  const [name, setName] = createSignal("");
  const [creating, setCreating] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const matches = createMemo(() =>
    files().filter((file) =>
      file.toLowerCase().includes(query().trim().toLowerCase()),
    ),
  );
  let revision = 0;
  onCleanup(() => {
    revision++;
  });
  const [truncated, setTruncated] = createSignal(false);
  function join(root: string, filename: string) {
    const base = root.replace(/[\\/]+$/, "");
    return `${base}/${filename}`;
  }
  async function refresh(root: string, env: WorkspaceEnv | null, quiet = false) {
    const id = ++revision;
    if (!quiet) setFiles([]);
    setTruncated(false);
    setError("");
    setBusy(!!root);
    if (!root) return;
    try {
      const result = await commands.fsGlob(
        format.glob,
        root,
        1000,
        env,
      );
      if (id !== revision) return;
      setTruncated(result.truncated);
      setFiles(
        result.hits.map((item) => item.rel).sort((a, b) => a.localeCompare(b)),
      );
    } catch (e) {
      if (id === revision) setError(String(e));
    } finally {
      if (id === revision) setBusy(false);
    }
  }
  createEffect(
    () => [props.root, props.workspace] as const,
    ([root, env]) => {
      setCreating(false);
      setName("");
      setQuery("");
      void refresh(root, env);
      if (root && format.watch) return format.watch(root, env, () => void refresh(root, env, true));
    },
  );
  async function create() {
    const root = props.root,
      env = props.workspace;
    if (!root || busy()) return;
    const filename = format.filename(name());
    if (!filename) {
      setError("Enter a file name without a path.");
      return;
    }
    const id = ++revision;
    const path = join(root, filename);
    setBusy(true);
    setError("");
    try {
      await editor.fsSaveFileAs(
        path,
        root,
        format.starter(filename),
        env,
      );
      if (id !== revision) return;
      setCreating(false);
      setName("");
      setQuery("");
      setFiles((prev) =>
        [...prev, filename].sort((a, b) => a.localeCompare(b)),
      );
      props.onOpen(path);
    } catch (e) {
      if (id === revision) setError(String(e));
    } finally {
      if (id === revision) setBusy(false);
    }
  }
  const input =
    "h-7 w-full min-w-0 rounded-md border border-koma-border bg-koma-bg px-2 text-xs focus-visible:outline-koma-accent";
  return (
    <section
      aria-label={`Workspace ${plural}`}
      class="flex h-full flex-col text-xs text-koma-fg"
    >
      <div class="flex h-9 shrink-0 items-center gap-1 border-b border-koma-border px-2">
        <h2 class="mr-auto">{format.title}</h2>
        <button
          type="button"
          aria-label={`New ${format.singular.toLowerCase()}`}
          title={`New ${format.singular.toLowerCase()}`}
          class="size-7 rounded-md text-lg hover:bg-koma-hover"
          disabled={!props.root || busy()}
          onClick={() => {
            setCreating(!creating());
            setError("");
          }}
        >
          +
        </button>
        <button
          type="button"
          aria-label={`Refresh ${plural}`}
          title={`Refresh ${plural}`}
          class="size-7 rounded-md text-base hover:bg-koma-hover"
          disabled={busy()}
          onClick={() => void refresh(props.root, props.workspace)}
        >
          ↻
        </button>
      </div>
      <div class="space-y-2 p-2">
        <Show when={creating()}>
          <form
            class="flex gap-1"
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <input
              class={input}
              ref={(el) => queueMicrotask(() => el.isConnected && el.focus())}
              aria-label={`${format.singular} name`}
              placeholder={format.placeholder}
              value={name()}
              onInput={(e) => setName(e.currentTarget.value)}
            />
            <button
              type="submit"
              class="h-7 rounded-md bg-koma-accent px-2.5 text-xs text-koma-bg"
              disabled={busy()}
            >
              Create
            </button>
          </form>
        </Show>
        <input
          type="search"
          aria-label={`Search ${plural}`}
          placeholder={`Search ${plural}…`}
          class={input}
          value={query()}
          onInput={(e) => setQuery(e.currentTarget.value)}
        />
        <Show when={truncated()}>
          <p>Showing the first 1,000 files.</p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="break-words text-destructive">
            {error()}
          </p>
        </Show>
      </div>
      <div class="min-h-0 flex-1 overflow-auto">
        <For
          each={matches()}
          fallback={
            <p class="px-2 text-koma-dim">
              {busy()
                ? "Loading…"
                : !props.root
                  ? "Open a workspace first."
                  : files().length
                    ? `No matching ${plural}.`
                    : format.empty}
            </p>
          }
        >
          {(file) => (
            <button
              type="button"
              title={file}
              class="block h-7 w-full truncate px-2 text-left hover:bg-koma-hover"
              onClick={() => props.onOpen(join(props.root, file))}
            >
              {file}
            </button>
          )}
        </For>
      </div>
    </section>
  );
}
