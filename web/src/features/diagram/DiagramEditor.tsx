import { IconButton } from "@/ui/icon-button";
import { ArrowTurnBackwardIcon, ArrowTurnForwardIcon } from "@hugeicons/core-free-icons";
import { createMemo, Show } from "solid-js";
import DiagramCanvas from "./DiagramCanvas";
import { parseDiagram } from "./model";

// Both the canvas and source editor use the same file document and undo stack.
export default function DiagramEditor(props: {
  source: string;
  dirty: boolean;
  raw: boolean;
  toggle(): void;
  save(): void;
  undo(): void;
  redo(): void;
}) {
  const parsed = createMemo(() =>
    props.raw ? null : parseDiagram(props.source),
  );
  const action =
    "h-7 shrink-0 rounded-md px-2 hover:bg-koma-hover focus-visible:ring-1 focus-visible:ring-koma-accent";
  return (
    <>
      <div
        role="toolbar"
        aria-label="Diagram file"
        class="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-koma-border bg-koma-panel px-2 py-1 text-xs text-koma-fg"
      >
        <button type="button" class={action} onClick={props.toggle}>
          {props.raw ? "Canvas" : "Source"}
        </button>
        <IconButton label="Undo" icon={ArrowTurnBackwardIcon} onClick={() => props.undo()} />
        <IconButton label="Redo" icon={ArrowTurnForwardIcon} onClick={() => props.redo()} />
        <button
          type="button"
          class={`${action} ml-auto text-koma-accent`}
          onClick={props.save}
        >
          {props.dirty ? "Save *" : "Save"}
        </button>
      </div>
      <Show when={parsed()}>
        {(result) => (
          <Show
            when={!result().error}
            fallback={
              <p role="alert" class="p-4 text-xs text-koma-fg">
                {result().error} Open Source to repair the JSON.
              </p>
            }
          >
            <div class="min-h-0 min-w-0 flex-1 overflow-hidden">
              <DiagramCanvas doc={result().doc} />
            </div>
          </Show>
        )}
      </Show>
    </>
  );
}
