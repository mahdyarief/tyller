import {
  commands,
  type RestorePreview_Serialize,
  type TurnView_Serialize,
  type WorkspaceEnv,
} from "@/core/commands";
import { errorMessage } from "@/core/errorMessage";
import { displayAgent } from "@/features/agents/lib/format";
import { Button } from "@/ui/button";
import { AlertDialog } from "@/ui/dialog";
import { createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { clock, files, refusalText } from "./model";

const EFFECT: Record<string, string> = {
  added: "comes back",
  deleted: "is removed",
};

/** Names every file before the files go back to before a turn. */
export function RestoreDialog(props: {
  root: string;
  workspace: WorkspaceEnv | null;
  turn: TurnView_Serialize;
  onDismiss(): void;
  onConfirm(tree: string): void;
}) {
  const [preview, setPreview] = createSignal<RestorePreview_Serialize>();
  const [error, setError] = createSignal<string>();
  let active = true;
  onCleanup(() => {
    active = false;
  });
  onSettled(() => {
    void commands
      .reviewRestorePreview(
        props.root,
        { kind: "beforeTurn", id: props.turn.id },
        props.workspace,
      )
      .then(
        (result) => {
          if (active) setPreview(result);
        },
        (cause) => {
          if (active) setError(errorMessage(cause));
        },
      );
  });
  const blocked = () => {
    const refusal = preview()?.refusal;
    return refusal ? refusalText(refusal) : error();
  };
  const may = () => !blocked() && !!preview()?.total;
  return (
    <AlertDialog
      title={`Go back to before ${displayAgent(props.turn.agent)}, ${clock(props.turn.startedAt)}?`}
      description="The files listed here become what they were when that turn began. Edits made since then go away too, your own as well. Commits stay. You can undo this afterwards."
      class="gap-3"
      onDismiss={props.onDismiss}
    >
      <Show when={blocked()}>
        {(text) => (
          <p role="alert" class="break-words text-destructive">
            {text()}
          </p>
        )}
      </Show>
      <Show when={!preview() && !error()}>
        <p role="status" class="text-muted-foreground">
          Looking at the files…
        </p>
      </Show>
      <Show when={preview()}>
        {(shown) => (
          <>
            <Show when={!shown().total && !shown().refusal}>
              <p>The files are already as they were then.</p>
            </Show>
            <Show when={shown().changes.length}>
              <ul
                aria-label="Files that change"
                class="max-h-52 space-y-1 overflow-y-auto rounded-md bg-muted/50 p-2 font-mono text-[11px]"
              >
                <For each={shown().changes} keyed={(change) => change.path}>
                  {(change) => (
                    <li class="flex gap-2">
                      <span class="min-w-0 flex-1 break-all">
                        {change().path}
                      </span>
                      <span class="shrink-0 font-sans text-muted-foreground">
                        {EFFECT[change().status] ?? "changes back"}
                      </span>
                    </li>
                  )}
                </For>
                <Show when={shown().total > shown().changes.length}>
                  <li class="font-sans text-muted-foreground">
                    and {shown().total - shown().changes.length} more
                  </li>
                </Show>
              </ul>
            </Show>
            <Show when={shown().unseen.length}>
              <p>
                {shown().unseen.map(displayAgent).join(", ")} is also open here,
                and Tyller cannot see whether it is writing now.
              </p>
            </Show>
            <Show when={shown().headMoved}>
              <p class="text-muted-foreground">
                There are commits since then. They stay, so the older files will
                show as uncommitted changes.
              </p>
            </Show>
            <Show when={shown().skipped.length}>
              <p class="break-words text-muted-foreground">
                Left alone:{" "}
                {shown()
                  .skipped.map((item) => item.path)
                  .join(", ")}
              </p>
            </Show>
          </>
        )}
      </Show>
      <div class="flex justify-end gap-2">
        <Button
          size="sm"
          variant="outline"
          data-dialog-initial-focus
          onClick={props.onDismiss}
        >
          Cancel
        </Button>
        <Button
          size="sm"
          variant="destructive"
          disabled={!may()}
          onClick={() => props.onConfirm(preview()!.tree)}
        >
          {may() ? `Go back (${files(preview()!.total)})` : "Go back"}
        </Button>
      </div>
    </AlertDialog>
  );
}
