import type { KeyBinding, ShortcutId } from "@/core/commands";
import {
  SHORTCUT_GROUPS,
  SHORTCUTS,
  shortcutLabel,
  shortcutNotes,
} from "@/features/shortcuts";
import { Button } from "@/ui/button";
import { AlertDialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Input } from "@/ui/input";
import { Kbd, KbdGroup } from "@/ui/kbd";
import {
  ArrowTurnBackwardIcon,
  Delete02Icon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { createMemo, createSignal, For, Show } from "solid-js";
import { ROW, SectionHeader, SettingGroup, useSettings } from "./SettingsForm";

const capture = (event: KeyboardEvent): KeyBinding | undefined => {
  if (
    event.repeat ||
    event.isComposing ||
    [
      "Control",
      "Shift",
      "Alt",
      "AltGraph",
      "Meta",
      "Dead",
      "Unidentified",
    ].includes(event.key)
  )
    return;
  const {
    key,
    ctrlKey: ctrl,
    altKey: alt,
    metaKey: meta,
    shiftKey: shift,
  } = event;
  if (!ctrl && !alt && !meta && (!shift || key.length === 1)) return;
  return { key, ctrl, alt, meta, shift };
};

export function ShortcutsSection() {
  const settings = useSettings();
  const [search, setSearch] = createSignal("");
  const [recording, setRecording] = createSignal<ShortcutId>();
  const [saving, setSaving] = createSignal(false);
  const [resetOpen, setResetOpen] = createSignal(false);
  let resetTrigger!: HTMLButtonElement;
  const filtered = createMemo(() => {
    const query = search().trim().toLowerCase();
    return SHORTCUTS.filter(
      (item) =>
        item.id !== "tab.selectByIndex" &&
        (item.label.toLowerCase().includes(query) ||
          item.group.toLowerCase().includes(query)),
    );
  });

  const notes = createMemo(() =>
    shortcutNotes(SHORTCUTS, settings.prefs.shortcuts),
  );

  const save = async (shortcuts: typeof settings.prefs.shortcuts) => {
    if (saving()) return;
    setSaving(true);
    try {
      await settings.update({ shortcuts });
    } catch {
      // The settings toast reports Rust validation errors.
    } finally {
      setSaving(false);
    }
  };

  const record = (id: ShortcutId, event: KeyboardEvent) => {
    if (recording() !== id) return;
    if (
      event.key === "Tab" &&
      !event.ctrlKey &&
      !event.altKey &&
      !event.metaKey
    )
      return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      setRecording(undefined);
      return;
    }
    const binding = capture(event);
    if (binding) {
      setRecording(undefined);
      void save({ ...settings.prefs.shortcuts, [id]: [binding] });
    }
  };

  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="Shortcuts"
        description="Click a shortcut, then press the new keys."
        action={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={saving()}
            ref={resetTrigger}
            onClick={() => setResetOpen(true)}
          >
            <Icon
              icon={ArrowTurnBackwardIcon}
              size={12}
              class="size-3"
              strokeWidth={2}
            />
            Reset All
          </Button>
        }
      />
      <div class="relative">
        <Icon
          icon={Search01Icon}
          size={14}
          strokeWidth={2}
          class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          type="search"
          aria-label="Search shortcuts"
          placeholder="Search shortcuts..."
          value={search()}
          onInput={(event) => setSearch(event.currentTarget.value)}
          class="pl-9"
        />
      </div>
      <div class="flex flex-col gap-5">
        <For each={SHORTCUT_GROUPS}>
          {(group) => {
            const items = createMemo(() =>
              filtered().filter((item) => item.group === group),
            );
            return (
              <Show when={items().length}>
                <SettingGroup title={group}>
                  <For each={items()}>
                    {(item) => {
                      const isRecording = () => recording() === item.id;
                      const binding = createMemo(() =>
                        shortcutLabel(item.id, settings.prefs.shortcuts),
                      );
                      const modified = () =>
                        settings.prefs.shortcuts[item.id] !== undefined;
                      return (
                        <div class={`group ${ROW}`}>
                          <span class="min-w-0 flex-1 basis-32 text-xs max-md:basis-24 font-medium">
                            {item.label}
                            <Show when={notes()[item.id]}>
                              {(note) => (
                                <span class="mt-0.5 block text-[11px] font-normal text-muted-foreground">
                                  {note()}
                                </span>
                              )}
                            </Show>
                          </span>
                          <div class="flex items-center gap-2">
                            <button
                              type="button"
                              disabled={saving()}
                              aria-label={
                                isRecording()
                                  ? `Recording shortcut for ${item.label}. Press Escape to cancel.`
                                  : `Change shortcut for ${item.label} (${binding() || "Unassigned"})`
                              }
                              onClick={(event) => {
                                event.currentTarget.focus();
                                setRecording(
                                  isRecording() ? undefined : item.id,
                                );
                              }}
                              onBlur={() => {
                                if (isRecording()) setRecording(undefined);
                              }}
                              onKeyDown={(event) => record(item.id, event)}
                              class="hit-area relative flex h-7 min-w-[100px] cursor-pointer items-center justify-end gap-1 rounded-md [--hit-width:100%] focus-visible:outline-2 focus-visible:outline-ring"
                            >
                              <Show
                                when={isRecording()}
                                fallback={
                                  <Show
                                    when={binding()}
                                    fallback={
                                      <span class="text-[11px] text-muted-foreground italic">
                                        Unassigned
                                      </span>
                                    }
                                  >
                                    <KbdGroup>
                                      <For each={binding().split(" ")}>
                                        {(token) => (
                                          <Kbd class="transition-colors group-hover:bg-accent group-hover:text-accent-foreground">
                                            {token}
                                          </Kbd>
                                        )}
                                      </For>
                                    </KbdGroup>
                                  </Show>
                                }
                              >
                                <span class="flex items-center gap-2 rounded bg-accent/50 px-2 py-1 text-[11px] ring-1 ring-accent">
                                  <span class="font-medium motion-safe:animate-pulse">
                                    Recording...
                                  </span>
                                  <span class="text-muted-foreground">
                                    (Esc to cancel)
                                  </span>
                                </span>
                              </Show>
                            </button>
                            <Show when={!isRecording()}>
                              <div class="flex items-center gap-1">
                                <Show when={modified()}>
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    size="icon"
                                    class="text-muted-foreground hover:text-foreground"
                                    disabled={saving()}
                                    onClick={() => {
                                      const next = {
                                        ...settings.prefs.shortcuts,
                                      };
                                      delete next[item.id];
                                      void save(next);
                                    }}
                                    aria-label={`Reset shortcut for ${item.label}`}
                                    title="Reset to default"
                                  >
                                    <Icon
                                      icon={ArrowTurnBackwardIcon}
                                      size={12}
                                      class="size-3"
                                    />
                                  </Button>
                                </Show>
                                <Button
                                  type="button"
                                  variant="ghost"
                                  size="icon"
                                  class="text-muted-foreground opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 hover:text-destructive pointer-coarse:opacity-100"
                                  disabled={saving()}
                                  onClick={() =>
                                    void save({
                                      ...settings.prefs.shortcuts,
                                      [item.id]: [],
                                    })
                                  }
                                  aria-label={`Clear shortcut for ${item.label}`}
                                  title="Clear shortcut"
                                >
                                  <Icon
                                    icon={Delete02Icon}
                                    size={12}
                                    class="size-3"
                                  />
                                </Button>
                              </div>
                            </Show>
                          </div>
                        </div>
                      );
                    }}
                  </For>
                </SettingGroup>
              </Show>
            );
          }}
        </For>
      </div>
      <Show when={resetOpen()}>
        <AlertDialog
          title="Reset all shortcuts?"
          returnFocus={resetTrigger}
          description="Every shortcut you changed goes back to its default. This cannot be undone."
          onDismiss={() => setResetOpen(false)}
        >
          <div class="flex justify-end gap-2">
            <Button
              type="button"
              variant="outline"
              data-dialog-initial-focus
              onClick={() => setResetOpen(false)}
            >
              Cancel
            </Button>
            <Button
              type="button"
              variant="destructive"
              onClick={() => {
                setResetOpen(false);
                void save({});
              }}
            >
              Reset All
            </Button>
          </div>
        </AlertDialog>
      </Show>
    </div>
  );
}
