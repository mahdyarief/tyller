import { WindowControls } from "@/app/WindowControls";
import { IS_MAC, USE_CUSTOM_WINDOW_CONTROLS } from "@/core/platform";
import { useNarrowViewport } from "@/core/useNarrowViewport";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import {
  ComputerTerminal02Icon,
  InformationCircleIcon,
  KeyboardIcon,
  PaintBoardIcon,
  Settings01Icon,
  SmartPhone01Icon,
  SourceCodeIcon,
  UserMultiple02Icon,
} from "@hugeicons/core-free-icons";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  createEffect,
  createSignal,
  dynamicComponent,
  For,
  Loading,
  lazy,
  onSettled,
  Show,
} from "solid-js";
import { SettingsProvider } from "./SettingsForm";
import { GeneralSection } from "./GeneralSection";

const tabs = [
  {
    id: "general",
    label: "General",
    icon: Settings01Icon,
    section: GeneralSection,
  },
  {
    id: "editor",
    label: "Editor",
    icon: SourceCodeIcon,
    section: lazy(() =>
      import("./EditorSection").then((m) => ({ default: m.EditorSection })),
    ),
  },
  {
    id: "themes",
    label: "Themes",
    icon: PaintBoardIcon,
    section: lazy(() =>
      import("./ThemesSection").then((m) => ({ default: m.ThemesSection })),
    ),
  },
  {
    id: "shortcuts",
    label: "Shortcuts",
    icon: KeyboardIcon,
    section: lazy(() =>
      import("./ShortcutsSection").then((m) => ({
        default: m.ShortcutsSection,
      })),
    ),
  },
  {
    id: "orchestration",
    label: "Agent Orchestration",
    icon: UserMultiple02Icon,
    section: lazy(() =>
      import("./AgentOrchestrationSection").then((m) => ({
        default: m.AgentOrchestrationSection,
      })),
    ),
  },
  {
    id: "cli-agents",
    label: "CLI Agents",
    icon: ComputerTerminal02Icon,
    section: lazy(() =>
      import("./CliAgentsSection").then((m) => ({
        default: m.CliAgentsSection,
      })),
    ),
  },
  {
    id: "remote",
    label: "Remote",
    icon: SmartPhone01Icon,
    section: lazy(() =>
      import("./RemoteSection").then((m) => ({ default: m.RemoteSection })),
    ),
  },
  {
    id: "about",
    label: "About",
    icon: InformationCircleIcon,
    section: lazy(() =>
      import("./AboutSection").then((m) => ({ default: m.AboutSection })),
    ),
  },
] as const;
export type SettingsTab = (typeof tabs)[number];
// Only a phone shows it: it stays out of the window's first load.
const SectionMenu = lazy(() =>
  import("./SectionMenu").then((m) => ({ default: m.SectionMenu })),
);
const LEGACY_TABS = new Set(["agents", "models", "ai", "connections"]);
function findTab(input: string | null) {
  const id = input && LEGACY_TABS.has(input) ? "general" : input;
  return tabs.find((t) => t.id === id);
}

/** `initialTab` and `onClose` render it as the `/app/` overlay. */
export function SettingsWindow(
  props: { initialTab?: string | null; onClose?: () => void } = {},
) {
  const [active, setActive] = createSignal(
    findTab(
      props.initialTab ?? new URL(location.href).searchParams.get("tab"),
    ) ?? tabs[0],
  );
  createEffect(
    () => props.initialTab,
    (tab) => {
      const found = tab ? findTab(tab) : undefined;
      if (found) setActive(found);
    },
  );
  const narrow = useNarrowViewport();
  const Section = dynamicComponent(() => active().section);
  onSettled(() => {
    if (!isTauri() || props.onClose) return;
    const stop = getCurrentWebviewWindow().listen<string>(
      "tyller:settings-tab",
      ({ payload }) => {
        const tab = findTab(payload);
        if (tab) setActive(tab);
      },
    );
    void stop.catch(console.error);
    return () => {
      void stop.then((fn) => fn()).catch(console.error);
    };
  });
  // The overlay hides a terminal that would otherwise keep the focus and get the keys.
  onSettled(() => {
    if (!props.onClose) return;
    const previous = document.activeElement;
    document.getElementById(`tab-${active().id}`)?.focus();
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected)
        previous.focus();
    };
  });
  // From the focused tab: `active` keeps its old value while a section loads.
  function navigate(event: KeyboardEvent, from: SettingsTab) {
    const index = tabs.indexOf(from);
    let next: number;
    switch (event.key) {
      case "Home":
        next = 0;
        break;
      case "End":
        next = tabs.length - 1;
        break;
      case "ArrowLeft":
        next = (index + tabs.length - 1) % tabs.length;
        break;
      case "ArrowRight":
        next = (index + 1) % tabs.length;
        break;
      default:
        return;
    }
    event.preventDefault();
    const tab = tabs[next];
    setActive(tab);
    document.getElementById(`tab-${tab.id}`)?.focus();
  }
  return (
    <div class="flex h-dvh flex-col overflow-hidden bg-background text-foreground select-none">
      <header
        data-tauri-drag-region
        class={[
          "flex h-11 shrink-0 items-center border-b border-border/60 bg-card/60",
          IS_MAC ? "pr-3 pl-22" : "pr-0 pl-3",
        ]}
      >
        <div
          data-tauri-drag-region
          class="flex min-w-0 flex-1 items-center overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
        >
          <Show
            when={!narrow()}
            fallback={
              <Loading>
                <SectionMenu
                  tabs={tabs}
                  active={active()}
                  onSelect={setActive}
                  focus={!!props.onClose}
                />
              </Loading>
            }
          >
            <div
              role="tablist"
              aria-label="Settings"
              class="hit-dense mx-auto flex items-center gap-0.5 [--hit-height:36px]"
            >
              <For each={tabs}>
                {(tab) => (
                  <button
                    type="button"
                    role="tab"
                    id={`tab-${tab.id}`}
                    aria-controls="settings-panel"
                    aria-selected={active() === tab ? "true" : "false"}
                    tabindex={active() === tab ? 0 : -1}
                    onKeyDown={(event) => navigate(event, tab)}
                    onClick={() => setActive(tab)}
                    class="hit-area relative inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium whitespace-nowrap text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/60 focus-visible:ring-inset aria-selected:bg-muted aria-selected:text-foreground"
                  >
                    <Icon icon={tab.icon} size={14} strokeWidth={1.75} />
                    <span>{tab.label}</span>
                  </button>
                )}
              </For>
            </div>
          </Show>
        </div>
        {props.onClose ? (
          <Button
            type="button"
            variant="ghost"
            class="mx-2 text-muted-foreground"
            onClick={() => props.onClose?.()}
          >
            Close
          </Button>
        ) : (
          USE_CUSTOM_WINDOW_CONTROLS && <WindowControls closeOnly />
        )}
      </header>
      <main class="min-h-0 flex-1 overflow-y-auto px-4 pt-5 pb-[calc(1.75rem+env(safe-area-inset-bottom))] sm:px-8 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        {/* biome-ignore lint/a11y/useAriaPropsSupportedByRole: Both roles take a label. */}
        <div
          role={narrow() ? "region" : "tabpanel"}
          id="settings-panel"
          aria-labelledby={`tab-${active().id}`}
          class="mx-auto w-full max-w-160"
        >
          <SettingsProvider>
            <Loading
              fallback={
                <p role="status" class="text-xs text-muted-foreground">
                  Loading…
                </p>
              }
            >
              <Section />
            </Loading>
          </SettingsProvider>
        </div>
      </main>
    </div>
  );
}
