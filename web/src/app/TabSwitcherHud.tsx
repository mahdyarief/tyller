import type { SpaceView_Serialize, Tab_Serialize } from "@/core/commands";
import { TabIcon, tabLabel } from "@/features/tabs";
import { createEffect, For, Show } from "solid-js";
import type { createTabSwitcher } from "./TabSwitcher";

function subtitle(tab: Tab_Serialize) {
  if (tab.kind === "terminal")
    return tab.cwd?.split(/[\\/]/).filter(Boolean).slice(-2).join("/");
  if (tab.kind === "editor" || tab.kind === "markdown")
    return tab.path.split(/[\\/]/).filter(Boolean).at(-2);
}

export default function TabSwitcherHud(props: {
  view?: SpaceView_Serialize;
  controller: ReturnType<typeof createTabSwitcher>;
}) {
  let list: HTMLDivElement | undefined;
  createEffect(
    () => {
      const state = props.controller.state();
      return state?.order[state.index];
    },
    (id) => {
      if (id === undefined) return;
      list
        ?.querySelector<HTMLElement>(`[data-tab-switcher-id="${id}"]`)
        ?.scrollIntoView?.({ block: "nearest" });
    },
  );
  return (
    <Show when={props.controller.state()}>
      {(s) => (
        <div
          aria-hidden="true"
          class="pointer-events-none fixed inset-0 z-[100] flex items-center justify-center"
        >
          <div
            ref={(element) => (list = element)}
            class="flex max-h-[60vh] w-72 flex-col gap-0.5 overflow-y-auto rounded-lg border border-border bg-popover p-1.5 shadow-2xl ring-1 ring-foreground/5"
          >
            <For each={s().order}>
              {(id) => (
                <Show when={props.view?.tabs.find((tab) => tab.id === id)}>
                  {(tab) => (
                    <div
                      data-tab-switcher-id={id}
                      class={[
                        "flex items-center gap-2 rounded-md px-2.5 py-1.5 text-xs",
                        s().order[s().index] === id
                          ? "bg-accent text-foreground"
                          : "text-muted-foreground",
                      ]}
                    >
                      <TabIcon tab={tab()} />
                      <span class="min-w-0 flex-1 truncate">
                        {tabLabel(tab())}
                      </span>
                      <Show when={subtitle(tab())}>
                        {(path) => (
                          <span class="shrink-0 truncate text-[10px] text-muted-foreground/55">
                            {path()}
                          </span>
                        )}
                      </Show>
                    </div>
                  )}
                </Show>
              )}
            </For>
          </div>
        </div>
      )}
    </Show>
  );
}
