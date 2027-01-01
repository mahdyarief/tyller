import { type Backdrop, commands, type EditorTheme } from "@/core/commands";
import {
  DEFAULT_THEME_ID,
  type Theme,
  useTheme,
  validateTheme,
} from "@/features/theme";
import { listBuiltinThemes } from "@/features/theme/themes";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { Switch } from "@/ui/switch";
import {
  Delete02Icon,
  Edit02Icon,
  PlusSignIcon,
} from "@hugeicons/core-free-icons";
import {
  createMemo,
  createSignal,
  For,
  flush,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import { BackgroundSettings } from "./appearance/BackgroundSettings";
import {
  EDITOR_THEME_LABELS,
  EDITOR_THEME_MODE,
  editorThemes,
} from "./appearance/editorThemes";
import { handOffThemeEdit, removeThemeFile } from "./appearance/themeFiles";
import { PreferenceSelect } from "./preferences/PreferenceControls";
import {
  SectionHeader,
  SettingGroup,
  SettingRow,
  SettingsError,
  useSettings,
} from "./SettingsForm";

const builtins = listBuiltinThemes();
const swatch = (theme: Theme, mode: "light" | "dark") =>
  (theme.variants[mode] ?? theme.variants.dark ?? theme.variants.light)?.colors;

export function ThemesSection() {
  const settings = useSettings();
  const theme = useTheme();
  const [backdrop, setBackdrop] = createSignal<Backdrop>("none");
  const [importError, setImportError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [pointer, setPointer] = createSignal<string>();
  const [focus, setFocus] = createSignal<string>();
  let themeInput!: HTMLInputElement;

  onSettled(() => {
    let alive = true;
    void commands.windowBackdropKind().then(
      (kind) => {
        if (alive) setBackdrop(kind);
      },
      () => undefined,
    );
    return () => {
      alive = false;
    };
  });

  onCleanup(() => theme?.previewThemeId(null));
  const mode = () => theme?.resolvedMode ?? "dark";
  const custom = () => theme?.customThemes ?? [];
  const themes = createMemo(() => [...builtins, ...custom()]);
  const sortedEditorThemes = createMemo(() => {
    const currentMode = mode();
    return [
      ...editorThemes.filter((id) => EDITOR_THEME_MODE[id] === currentMode),
      ...editorThemes.filter((id) => EDITOR_THEME_MODE[id] !== currentMode),
    ];
  });

  // Hover takes precedence over keyboard focus. Both are transient, so a
  // section switch or a failed save can always return to the topic selection.
  const preview = (id?: string) => theme?.previewThemeId(id ?? null);
  const submit = (
    action: () => Promise<void>,
    report?: (message: string) => void,
  ) => {
    // A second click or drop can arrive before Solid disables the controls.
    flush();
    if (busy()) return;
    setBusy(true);
    settings.submit(async () => {
      try {
        await action();
      } finally {
        setBusy(false);
      }
    }, report);
  };

  const importFiles = (files: File[]) => {
    if (!files.length) return;
    submit(async () => {
      setImportError("");
      for (const file of files) {
        try {
          const result = validateTheme(JSON.parse(await file.text()));
          if (!result.ok) throw new Error(result.error);
          await commands.themesCustomSave(result.theme, true);
          await settings.update({ themeId: result.theme.id }, undefined, null);
        } catch (error) {
          throw new Error(
            `${file.name}: ${error instanceof Error ? error.message : String(error)}`,
          );
        }
      }
    }, setImportError);
  };

  const edit = (request: Parameters<typeof handOffThemeEdit>[0]) =>
    submit(() => handOffThemeEdit(request));

  const remove = (id: string) =>
    submit(async () => {
      if (settings.prefs.themeId === id)
        await settings.update({ themeId: DEFAULT_THEME_ID }, undefined, null);
      preview();
      await commands.themesCustomDelete(id);
      await removeThemeFile(id);
    });

  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="Themes"
        description="Theme, background image, and customization."
      />
      <Show when={backdrop() !== "none"}>
        <SettingGroup title="Window">
          <SettingRow
            label={
              backdrop() === "mica" ? "Mica background" : "Window vibrancy"
            }
            description={
              backdrop() === "mica"
                ? "Blend the header, status bar and gutters into the wallpaper. Windows 11 only."
                : "Frost the header, status bar and gutters. Panes stay solid."
            }
          >
            <Switch
              aria-label={
                backdrop() === "mica" ? "Mica background" : "Window vibrancy"
              }
              checked={settings.prefs.windowVibrancy}
              onCheckedChange={(value) =>
                void settings
                  .update({ windowVibrancy: value })
                  .catch(() => undefined)
              }
            />
          </SettingRow>
        </SettingGroup>
      </Show>
      {/* biome-ignore lint/a11y/noStaticElementInteractions: The file picker provides the keyboard alternative to drag and drop. */}
      <div
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => {
          event.preventDefault();
          importFiles(Array.from(event.dataTransfer?.files ?? []));
        }}
      >
        <SettingGroup
          title="Theme"
          plain
          action={
            <div class="flex items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy()}
                onClick={() => edit({ action: "create" })}
              >
                <Icon
                  icon={PlusSignIcon}
                  size={11}
                  strokeWidth={2}
                  class="size-3"
                />
                Create
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy()}
                onClick={() => themeInput.click()}
              >
                Import .tyller-theme
              </Button>
            </div>
          }
        >
          <input
            ref={themeInput}
            aria-label="Theme files"
            type="file"
            accept=".tyller-theme,.json,application/json"
            multiple
            hidden
            onChange={(event) => {
              importFiles(Array.from(event.currentTarget.files ?? []));
              event.currentTarget.value = "";
            }}
          />
          <SettingsError message={importError()} />
          <div class="grid grid-cols-1 gap-2 sm:grid-cols-2 pointer-coarse:pt-0.5">
            <For each={themes()}>
              {(entry) => {
                const colors = () => swatch(entry, mode());
                const selected = () => settings.prefs.themeId === entry.id;
                const isCustom = () => custom().includes(entry);
                return (
                  <div
                    class={[
                      "group relative rounded-lg border transition-all",
                      selected()
                        ? "border-foreground/60 ring-1 ring-foreground/20"
                        : "border-border/60 hover:border-border",
                    ]}
                  >
                    <button
                      type="button"
                      aria-pressed={selected() ? "true" : "false"}
                      disabled={busy()}
                      class={[
                        "flex h-full w-full items-center gap-3 rounded-lg p-2.5 text-left focus-visible:outline-2 focus-visible:outline-ring",
                        { "pr-16": isCustom() },
                      ]}
                      onPointerEnter={(event) => {
                        if (event.pointerType && event.pointerType !== "mouse")
                          return;
                        setPointer(entry.id);
                        preview(entry.id);
                      }}
                      onPointerLeave={() => {
                        setPointer(undefined);
                        preview(focus());
                      }}
                      onFocus={(event) => {
                        if (!event.currentTarget.matches(":focus-visible"))
                          return;
                        setFocus(entry.id);
                        preview(pointer() ?? entry.id);
                      }}
                      onBlur={() => {
                        setFocus(undefined);
                        preview(pointer());
                      }}
                      onKeyDown={(event) => {
                        if (event.key !== "Escape") return;
                        // The first Escape ends the preview, the next closes Settings.
                        if (pointer() || focus()) event.preventDefault();
                        setPointer(undefined);
                        setFocus(undefined);
                        preview();
                      }}
                      onClick={() => {
                        void settings
                          .update({ themeId: entry.id })
                          .catch(() => {
                            if (pointer() === entry.id || focus() === entry.id)
                              preview();
                          });
                      }}
                    >
                      <span
                        class="flex h-10 w-14 shrink-0 items-center justify-center gap-1 rounded-md border border-border/40"
                        style={{
                          background:
                            colors()?.background ?? "var(--background)",
                        }}
                      >
                        <span
                          class="h-5 w-2 rounded-sm"
                          style={{
                            background:
                              colors()?.primary ??
                              colors()?.accent ??
                              "var(--accent)",
                          }}
                        />
                        <span
                          class="h-5 w-2 rounded-sm opacity-70"
                          style={{
                            background:
                              colors()?.foreground ?? "var(--foreground)",
                          }}
                        />
                        <span
                          class="h-5 w-2 rounded-sm"
                          style={{
                            background: colors()?.muted ?? "var(--muted)",
                          }}
                        />
                      </span>
                      <span class="flex min-w-0 flex-1 flex-col">
                        <span class="truncate text-xs font-medium">
                          {entry.name}
                        </span>
                        <Show when={entry.description}>
                          <span class="truncate text-[11px] text-muted-foreground">
                            {entry.description}
                          </span>
                        </Show>
                      </span>
                    </button>
                    <Show when={isCustom()}>
                      <div class="absolute inset-y-0 right-2 flex items-center gap-0.5 opacity-0 transition group-focus-within:opacity-100 group-hover:opacity-100 pointer-coarse:opacity-100">
                        <Button
                          type="button"
                          aria-label={`Edit ${entry.name}`}
                          title="Edit theme"
                          variant="ghost"
                          size="icon-xs"
                          class="text-muted-foreground hover:text-foreground"
                          disabled={busy()}
                          onClick={() => edit({ action: "edit", id: entry.id })}
                        >
                          <Icon
                            icon={Edit02Icon}
                            size={12}
                            strokeWidth={1.75}
                          />
                        </Button>
                        <Button
                          type="button"
                          aria-label={`Remove ${entry.name}`}
                          title="Remove theme"
                          variant="destructive"
                          size="icon-xs"
                          disabled={busy()}
                          onClick={() => remove(entry.id)}
                        >
                          <Icon
                            icon={Delete02Icon}
                            size={12}
                            strokeWidth={1.75}
                          />
                        </Button>
                      </div>
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>
        </SettingGroup>
      </div>
      <SettingGroup title="Editor">
        <SettingRow
          label="Editor theme"
          description="Colors of code. Auto follows the app theme."
        >
          <PreferenceSelect<EditorTheme>
            label="Editor theme"
            class="w-44"
            value={settings.prefs.editorTheme}
            choices={[
              { value: "auto", label: "Auto (match app theme)" },
              ...sortedEditorThemes().map((id, index) => ({
                value: id,
                label: EDITOR_THEME_LABELS[id],
                disabled: EDITOR_THEME_MODE[id] !== mode(),
                separatorBefore: index === 0,
              })),
            ]}
            onChange={(editorTheme) => settings.update({ editorTheme })}
          />
        </SettingRow>
      </SettingGroup>
      <BackgroundSettings />
    </div>
  );
}
