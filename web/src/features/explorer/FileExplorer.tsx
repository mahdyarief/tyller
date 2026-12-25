import { Icon } from "@/ui/Icon";
import { Folder01Icon } from "@hugeicons/core-free-icons";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { useStateStreamToken } from "@/core/state";
import { sameScope, samePlace } from "./explorerScope";
import type { Props, Scope } from "./explorerScope";
import { Explorer } from "./ExplorerTree";

export type FileExplorerHandle = {
  focus(): void;
  isFocused(): boolean;
  focusSearch(): void;
  reveal(path: string): void;
};

export function FileExplorer(props: Props) {
  const token = useStateStreamToken();
  // The Space's folder instead of the terminal's, until the terminal moves.
  const [atSpaceRoot, setAtSpaceRoot] = createSignal(false);
  const [ready, setReady] = createSignal<Scope>();
  const [search, setSearch] = createSignal(false);
  const [query, setQuery] = createSignal("");
  let host: HTMLDivElement | undefined;
  let focusMoves = false;
  createEffect(
    () => [props.rootPath, props.spaceId, token()] as const,
    () => {
      setAtSpaceRoot(false);
    },
  );
  const below = () => !!props.spaceRoot && props.rootPath !== props.spaceRoot;
  const scope = createMemo((): Scope | null => {
    const { spaceId, workspace } = props;
    const rootPath =
      atSpaceRoot() && props.spaceRoot ? props.spaceRoot : props.rootPath;
    if (!rootPath || !spaceId) return null;
    return { rootPath, spaceId, workspace: workspace ?? null };
  });
  // The folder on screen stays until the next one has its rows.
  const layers = createMemo((previous: Scope[] | undefined): Scope[] => {
    const wanted = scope();
    if (!wanted) return [];
    const next = previous?.find((item) => sameScope(item, wanted)) ?? wanted;
    const shown = previous?.find((item) => item === ready());
    return shown &&
      shown !== next &&
      samePlace(shown, next) &&
      props.visible !== false
      ? [shown, next]
      : [next];
  });
  return (
    <Show
      when={layers().length}
      fallback={
        <div class="flex h-full flex-col items-center justify-center gap-2 p-6 text-center">
          <Icon
            icon={Folder01Icon}
            size={24}
            strokeWidth={1.5}
            class="text-muted-foreground"
          />
          <div class="text-xs text-muted-foreground">No current directory</div>
        </div>
      }
    >
      <div
        class="relative h-full"
        ref={(element) => {
          host = element;
        }}
      >
        <For each={layers()}>
          {(scope) => (
            <div
              class={["absolute inset-0", layers()[0] !== scope && "invisible"]}
              aria-hidden={layers()[0] !== scope ? "true" : undefined}
            >
              <Explorer
                {...props}
                scope={scope}
                front={layers()[0] === scope}
                search={search()}
                setSearch={setSearch}
                query={query()}
                setQuery={setQuery}
                onReady={() => {
                  focusMoves = !!host?.contains(document.activeElement);
                  setReady(scope);
                }}
                onFail={() => {
                  if (below() && scope.rootPath !== props.spaceRoot)
                    setAtSpaceRoot(true);
                  else setReady(scope);
                }}
                takeFocus={() => {
                  const take = focusMoves;
                  focusMoves = false;
                  return take;
                }}
                spaceRootToggle={
                  below()
                    ? {
                        up: !atSpaceRoot(),
                        toggle: () => setAtSpaceRoot((value) => !value),
                      }
                    : undefined
                }
              />
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}
