import {
  mermaidConfig,
  watchMermaidTheme,
} from "@/features/markdown/loadMermaid";
import { Icon } from "@/ui/icon";
import {
  FloppyDiskIcon,
  Link01Icon,
  LinkOffIcon,
  PlusIcon,
  RedoIcon,
  UndoIcon,
} from "@hugeicons/core-free-icons";
import { Portal } from "@solidjs/web";
import { MermaidWysiwygEditor } from "@visimer/core";
import { MermaidCanvasView } from "@visimer/dom";
import mermaid from "mermaid";
import {
  createEffect,
  createSignal,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";

export default function MermaidBuilder(props: {
  source: string;
  change(previous: string, next: string): void;
  undo(): void;
  redo(): void;
  save(): void;
  dirty: boolean;
  toolbarHost?: HTMLElement;
}) {
  let host!: HTMLDivElement;
  let editor: MermaidWysiwygEditor | undefined;
  let canvas: MermaidCanvasView | undefined;
  const [ready, setReady] = createSignal(false);
  const [connect, setConnect] = createSignal(false);
  const [error, setError] = createSignal("");
  // CodeMirror owns history. Recreate the canvas on external changes so that
  // pending inline edits cannot be committed against a newer document.
  let last: string | undefined;
  createEffect(
    () => props.source,
    (code) => {
      if (editor && code === last) return;
      dispose();
      last = code;
      setReady(false);
      setConnect(false);
      setError("");
      try {
        const current = new MermaidWysiwygEditor({ code });
        if (!current.result.flowchart) {
          setError(
            "Visual editing supports flowcharts. Use Source or Split for this diagram.",
          );
          return;
        }
        editor = current;
        canvas = new MermaidCanvasView({
          container: host,
          editor: current,
          mermaid,
          panZoom: true,
          mermaidConfig: mermaidConfig(),
          accentColor: "var(--color-koma-accent)",
        });
        canvas.on("render", ({ ok, error }) => {
          if (editor !== current) return;
          setReady(ok);
          setError(ok ? "" : error || "Check the syntax in Source.");
        });
        canvas.on("toolChange", (tool) => setConnect(tool === "connect"));
        unsubscribe = current.on("change", (event) => {
          if (editor !== current || last === undefined || event.code === last)
            return;
          const previous = last;
          last = event.code;
          props.change(previous, event.code);
        });
      } catch (e) {
        dispose();
        setError(String(e));
      }
    },
  );
  let unsubscribe: (() => void) | undefined;
  function dispose() {
    unsubscribe?.();
    unsubscribe = undefined;
    editor = undefined;
    canvas?.destroy();
    canvas = undefined;
  }
  onCleanup(dispose);
  onCleanup(
    watchMermaidTheme((theme) =>
      canvas?.setMermaidConfig(mermaidConfig(theme)),
    ),
  );
  function key(event: KeyboardEvent) {
    if (!(event.ctrlKey || event.metaKey)) return;
    const k = event.key.toLowerCase();
    if (k !== "z" && k !== "y" && k !== "s") return;
    if (
      (event.target as HTMLElement).closest(
        'input, textarea, [contenteditable="true"]',
      )
    )
      return;
    event.preventDefault();
    event.stopPropagation();
    if (k === "s") props.save();
    else if (k === "y" || event.shiftKey) props.redo();
    else props.undo();
  }
  onSettled(() => {
    host.addEventListener("keydown", key, true);
    return () => host.removeEventListener("keydown", key, true);
  });
  const action =
    "relative flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-koma-dim hover:bg-koma-hover hover:text-koma-fg focus-visible:outline-koma-accent aria-pressed:bg-koma-active aria-pressed:text-koma-accent disabled:opacity-50";
  const Toolbar = () => (
    <div
      role="toolbar"
      aria-label="Mermaid tools"
      class="flex shrink-0 items-center gap-0.5"
    >
      <button
        type="button"
        class={action}
        aria-label="Add node"
        title="Add node"
        disabled={!ready()}
        onClick={() =>
          editor?.dispatch({ type: "addNode", label: "Step" }, "canvas")
        }
      >
        <Icon icon={PlusIcon} size={15} strokeWidth={1.7} />
      </button>
      <button
        type="button"
        class={action}
        aria-label={connect() ? "Cancel connect" : "Connect"}
        title={
          connect()
            ? "Cancel connect"
            : "Connect nodes by dragging between them"
        }
        disabled={!ready()}
        aria-pressed={connect() ? "true" : "false"}
        onClick={() => canvas?.setTool(connect() ? "select" : "connect")}
      >
        <Icon
          icon={connect() ? LinkOffIcon : Link01Icon}
          size={15}
          strokeWidth={1.7}
        />
      </button>
      <button
        type="button"
        class={action}
        aria-label="Undo"
        title="Undo"
        onClick={props.undo}
      >
        <Icon icon={UndoIcon} size={15} strokeWidth={1.7} />
      </button>
      <button
        type="button"
        class={action}
        aria-label="Redo"
        title="Redo"
        onClick={props.redo}
      >
        <Icon icon={RedoIcon} size={15} strokeWidth={1.7} />
      </button>
      <button
        type="button"
        class={`${action} ml-auto text-koma-accent`}
        aria-label={props.dirty ? "Save *" : "Save"}
        title={props.dirty ? "Save changes" : "Save"}
        onClick={props.save}
      >
        <Icon icon={FloppyDiskIcon} size={15} strokeWidth={1.7} />
        <Show when={props.dirty}>
          <span
            class="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-koma-accent"
            aria-hidden="true"
          />
        </Show>
      </button>
    </div>
  );
  return (
    <section
      class="flex h-full min-h-0 flex-col text-xs"
      aria-label="Mermaid builder"
    >
      <Show when={props.toolbarHost} fallback={<Toolbar />}>
        {(target) => (
          <Portal mount={target()}>
            <Toolbar />
          </Portal>
        )}
      </Show>
      <Show when={error()}>
        <p role="alert" class="select-text p-2">
          {error()}
        </p>
      </Show>
      <div class="relative min-h-0 flex-1" ref={host} />
    </section>
  );
}
