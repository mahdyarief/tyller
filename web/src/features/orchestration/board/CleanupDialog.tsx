import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Select } from "@/ui/select";
import { Switch } from "@/ui/switch";
import { For, onSettled, Show, untrack } from "solid-js";
import type { BoardSpace } from "./boardRequests";
import { cleanupDay } from "./CleanupNotice";
import { AGES, type CleanupRequests, type CleanupRow, createCleanup } from "./cleanupState";
import { countTasks } from "./transfer";

function result({ preview, removed }: CleanupRow) {
  if (!preview) return "Counting…";
  const left = preview.count ? countTasks(preview.count) : "Nothing to remove";
  if (removed === undefined) return left;
  return preview.count ? `Removed ${removed}, ${left} left` : `Removed ${countTasks(removed)}`;
}

/** Shows what a cleanup removes in every Space, before it removes that. */
export default function CleanupDialog(props: {
  /** Where this person may remove tasks. */
  spaces: readonly BoardSpace[];
  /** The names of the shown Spaces where they may not. */
  leftOut: readonly string[];
  requests: CleanupRequests;
  close: () => void;
}) {
  const cleanup = createCleanup(
    untrack(() => props.spaces),
    untrack(() => props.requests),
  );
  onSettled(() => void cleanup.look());
  return (
    <Dialog
      title="Clean up finished tasks"
      description="Removes tasks from the list only. Workers, branches, worktrees, pull requests and chat stay."
      onDismiss={() => props.close()}
      class="gap-4 [font-family:system-ui,sans-serif] sm:max-w-lg"
    >
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <span>Finished</span>
        <Select
          label="Finished"
          value={cleanup.age()}
          options={AGES}
          disabled={cleanup.busy()}
          onChange={(value) => void cleanup.look(value)}
        />
      </div>
      <ul class="grid min-w-0 gap-3" aria-label="Spaces" aria-live="polite">
        <For each={cleanup.rows()} keyed={(row) => row.space.key}>
          {(row) => (
            <li class="grid min-w-0 gap-1">
              <div class="flex min-w-0 items-baseline gap-2">
                <span class="min-w-0 flex-1 truncate font-medium">{row().space.name}</span>
                <Show when={row().preview || !row().error}>
                  <span class="shrink-0 tabular-nums">{result(row())}</span>
                </Show>
              </div>
              <Show when={row().error}>
                <p role="alert" class="break-words text-destructive">{row().error}</p>
              </Show>
              <Show when={row().preview}>
                {(preview) => (
                  <label class="flex min-w-0 items-center gap-2 text-koma-dim pointer-coarse:relative pointer-coarse:min-h-11">
                    <Switch
                      class="pointer-coarse:static pointer-coarse:[&>input]:inset-0 pointer-coarse:[&>input]:size-full"
                      size="sm"
                      checked={preview().auto}
                      disabled={cleanup.busy()}
                      onCheckedChange={(on) => void cleanup.setAuto(row().space, on)}
                    />
                    <span class="min-w-0 break-words">
                      Remove automatically after 90 days
                      {preview().auto && preview().autoFrom
                        ? `, starting ${cleanupDay(preview().autoFrom ?? 0)}`
                        : ""}
                      <span class="sr-only"> in {row().space.name}</span>
                    </span>
                  </label>
                )}
              </Show>
            </li>
          )}
        </For>
      </ul>
      <Show when={props.leftOut.length}>
        <p class="break-words text-koma-dim">
          Left out, because you cannot change them here: {props.leftOut.join(", ")}.
        </p>
      </Show>
      <Show when={cleanup.failed()}>
        <p role="alert" class="break-words text-destructive">{cleanup.failed()}</p>
      </Show>
      <p role="status" class={cleanup.saved() ? "break-words" : "sr-only"}>
        {cleanup.saved()}
      </p>
      <div class="flex min-w-0 flex-wrap items-center justify-end gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={cleanup.busy() || cleanup.counting() || !cleanup.total()}
          onClick={() => void cleanup.save()}
        >
          Export first
        </Button>
        <Button
          size="sm"
          variant="destructive"
          disabled={cleanup.busy() || cleanup.counting() || !cleanup.total()}
          onClick={() => void cleanup.remove()}
        >
          {cleanup.total() ? `Remove ${countTasks(cleanup.total())}` : "Remove"}
        </Button>
      </div>
    </Dialog>
  );
}
