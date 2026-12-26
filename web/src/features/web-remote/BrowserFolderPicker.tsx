import { fsListDirsScoped, type ScopedDirListing } from "@/web/remoteApi";
import { errorMessage } from "@/core/errorMessage";
import { folderPickerRequest, settleFolderPicker } from "./folderPickerStore";

import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Input } from "@/ui/input";
import { ArrowUp01Icon, Folder01Icon } from "@hugeicons/core-free-icons";

import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";

/** Remote folder picker dialog (§9.2). Renders while a pick is pending. */
export function BrowserFolderPicker() {
  return (
    <Show when={folderPickerRequest()}>
      {(r) => <Picker spaceId={r().spaceId} start={r().start} />}
    </Show>
  );
}

function Picker(props: { spaceId: string; start?: string }) {
  const [listing, setListing] = createSignal<ScopedDirListing | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [path, setPath] = createSignal<string>(props.start ?? "");
  let lastTarget: string | undefined = props.start;
  let seq = 0;

  const load = (target?: string) => {
    const mine = ++seq;
    setError(null);
    setListing(null);
    void fsListDirsScoped(props.spaceId, target).then(
      (result) => {
        if (mine !== seq) return;
        lastTarget = target;
        setListing(result);
        setPath(result.path);
      },
      (err) => {
        if (mine !== seq) return;
        lastTarget = target;
        setError(errorMessage(err));
        setPath(target ?? "");
      },
    );
  };

  createEffect(
    () => props.start,
    (s) => {
      setPath(s ?? "");
      load(s);
    },
  );

  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape" && folderPickerRequest()) {
      event.preventDefault();
      settleFolderPicker(null);
    }
  };
  if (typeof window !== "undefined") {
    window.addEventListener("keydown", onKey);
    onCleanup(() => window.removeEventListener("keydown", onKey));
  }

  const dismiss = () => settleFolderPicker(null);

  const submitPath = () => {
    const trimmed = path().trim();
    load(trimmed || undefined);
  };

  const open = () => {
    const l = listing();
    if (l) settleFolderPicker(l.path);
  };

  const retry = () => {
    load(lastTarget);
  };

  return (
    <Dialog
      title="Open Folder"
      description="Pick a folder on the machine Tyller runs on."
      onDismiss={dismiss}
      class="sm:max-w-lg"
    >
      <form
        class="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          submitPath();
        }}
      >
        <Input
          value={path()}
          onInput={(e) => setPath(e.currentTarget.value)}
          placeholder="/home/me/project"
          class="font-mono text-xs"
          aria-label="Folder path"
          autofocus
        />
        <Button type="submit" variant="outline">
          Go
        </Button>
      </form>
      <div class="h-72 overflow-auto rounded-md border bg-muted/30 p-1 text-[12px]">
        <Show when={error()}>
          {(e) => (
            <div class="flex h-full flex-col items-center justify-center gap-2 p-4 text-center">
              <span class="text-red-600 dark:text-red-400">{e()}</span>
              <Button size="sm" variant="outline" onClick={retry}>
                Try again
              </Button>
            </div>
          )}
        </Show>
        <Show when={!error() && !listing()}>
          <div class="grid h-full place-items-center text-muted-foreground">
            Loading…
          </div>
        </Show>
        <Show when={listing()}>
          {(l) => (
            <>
              <div
                class="truncate px-2 py-1 font-mono text-muted-foreground"
                title={l().path}
              >
                {l().path}
              </div>
              <Show when={l().parent !== null}>
                <button
                  type="button"
                  aria-label="Parent folder"
                  onClick={() => {
                    const parent = l().parent;
                    if (parent) {
                      setPath(parent);
                      load(parent);
                    }
                  }}
                  class="flex w-full items-center gap-2 rounded-md px-2 py-1 text-left hover:bg-accent"
                >
                  <Icon icon={ArrowUp01Icon} size={14} strokeWidth={1.75} />
                  <span class="truncate">..</span>
                </button>
              </Show>
              <Show
                when={l().dirs.length > 0}
                fallback={
                  <div class="px-2 py-1 text-muted-foreground">No folders here.</div>
                }
              >
                <For each={l().dirs}>
                  {(dir) => (
                    <button
                      type="button"
                      onClick={() => {
                        setPath(dir.path);
                        load(dir.path);
                      }}
                      class="flex w-full items-center gap-2 rounded-md px-2 py-1 text-left hover:bg-accent"
                    >
                      <Icon icon={Folder01Icon} size={14} strokeWidth={1.75} />
                      <span class="truncate">{dir.name}</span>
                    </button>
                  )}
                </For>
              </Show>
            </>
          )}
        </Show>
      </div>
      <div class="flex justify-end gap-2">
        <Button variant="outline" onClick={dismiss}>
          Cancel
        </Button>
        <Button onClick={open} disabled={!listing()}>
          Open
        </Button>
      </div>
    </Dialog>
  );
}
