import type { EditorFormatter } from "@/core/commands";
import { shortcutLabel } from "@/features/shortcuts";
import { EXPOSED_LANGUAGES } from "@/features/tabs";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/icon";
import { NUMBER_INPUT } from "@/ui/number-input";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { For, Show } from "solid-js";
import { LspServersGroup } from "./preferences/LspServersGroup";
import {
  PreferenceInput,
  PreferenceSelect,
  ToggleRow,
} from "./preferences/PreferenceControls";
import { SectionHeader, SettingGroup, SettingRow, useSettings } from "./SettingsForm";

const FONT_SIZES = [10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24].map(
  (size) => [size, `${size} px`] as const,
);
const FORMATTERS: readonly (readonly [EditorFormatter, string])[] = [
  ["lsp", "Language server"],
  ["biome", "Biome"],
  ["prettier", "Prettier"],
  ["ruff", "Ruff"],
  ["rustfmt", "rustfmt"],
  ["gofmt", "gofmt"],
  ["clang-format", "clang-format"],
  ["shfmt", "shfmt"],
  ["zigfmt", "zig fmt"],
  ["custom", "Custom command"],
];

export function EditorSection() {
  const settings = useSettings();
  const prefs = () => settings.prefs;
  const usesCustom = () =>
    prefs().editorFormatter === "custom" ||
    Object.values(prefs().editorFormatterByLang).includes("custom");

  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="Editor"
        description="Editing, saving and language servers."
      />
      <SettingGroup title="Appearance">
        <SettingRow
          label="Font size"
          description="Text size of the code editor."
        >
          <PreferenceSelect
            label="Font size"
            value={prefs().editorFontSize}
            choices={FONT_SIZES}
            onChange={(editorFontSize) => settings.update({ editorFontSize })}
          />
        </SettingRow>
      </SettingGroup>
      <SettingGroup title="Editing">
        <ToggleRow
          label="Vim mode"
          description="Vim keys in the code editor."
          field="vimMode"
        />
        <ToggleRow
          label="Word wrap"
          description="Wrap long lines instead of scrolling sideways."
          field="editorWordWrap"
        />
        <Show when={prefs().editorWordWrap}>
          <NumberRow
            label="Wrap column"
            description="Wrap here, or earlier when the editor is narrower."
            value={prefs().editorWordWrapColumn}
            min={20}
            max={500}
            step={1}
            unit="columns"
            onCommit={(editorWordWrapColumn) =>
              settings.update({ editorWordWrapColumn })
            }
          />
        </Show>
      </SettingGroup>
      <SettingGroup title="Saving">
        <ToggleRow
          label="Auto save"
          description="Save changed files by themselves after a delay."
          field="editorAutoSave"
        />
        <Show when={prefs().editorAutoSave}>
          <NumberRow
            label="Auto save delay"
            description="Wait this long after a change."
            value={prefs().editorAutoSaveDelay}
            min={100}
            max={60000}
            step={100}
            unit="ms"
            onCommit={(editorAutoSaveDelay) =>
              settings.update({ editorAutoSaveDelay })
            }
          />
        </Show>
        <ToggleRow
          label="Format on save"
          description={`When you save with ${shortcutLabel("editor.save", prefs().shortcuts)} or :w.`}
          field="editorFormatOnSave"
        />
        <Show when={prefs().editorFormatOnSave}>
          <SettingRow
            label="Formatter"
            description="A language server formats before saving; other tools run on the saved file."
          >
            <PreferenceSelect
              label="Formatter"
              value={prefs().editorFormatter}
              choices={FORMATTERS}
              class="w-40"
              onChange={(editorFormatter) =>
                settings.update({ editorFormatter })
              }
            />
          </SettingRow>
          <Show when={usesCustom()}>
            <SettingRow
              label="Custom command"
              description="Runs on the saved file. {file} becomes its path, or the path is added at the end."
              below
            >
              <PreferenceInput
                label="Custom command"
                class="w-64 font-mono max-md:w-full"
                value={prefs().editorCustomFormatCommand}
                placeholder="mytool --fix {file}"
                onCommit={(editorCustomFormatCommand) =>
                  settings.update({ editorCustomFormatCommand })
                }
              />
            </SettingRow>
          </Show>
          <FormatterOverrides />
        </Show>
      </SettingGroup>
      <LspServersGroup />
    </div>
  );
}

function FormatterOverrides() {
  const settings = useSettings();
  const byLang = () => settings.prefs.editorFormatterByLang;
  const unused = () =>
    EXPOSED_LANGUAGES.filter((language) => !(language.ext in byLang()));
  const update = (editorFormatterByLang: Record<string, EditorFormatter>) =>
    settings.update({ editorFormatterByLang });

  return (
    <>
      <SettingRow
        label="Language overrides"
        description="Another formatter for some languages, such as Ruff for Python."
      >
        <Button
          type="button"
          variant="outline"
          disabled={unused().length === 0}
          onClick={() => {
            const first = unused()[0];
            if (first)
              void update({ ...byLang(), [first.ext]: "lsp" }).catch(() => {});
          }}
        >
          Add override
        </Button>
      </SettingRow>
      <For each={Object.keys(byLang())}>
        {(lang) => (
          <div class="flex flex-wrap items-center justify-end gap-2 px-3 py-2">
            <PreferenceSelect
              label={`Language for ${lang} override`}
              value={lang}
              class="w-44"
              choices={EXPOSED_LANGUAGES.filter(
                ({ ext }) => ext === lang || !(ext in byLang()),
              ).map(({ ext, name }) => [ext, name])}
              onChange={(nextLang) => {
                if (nextLang === lang) return;
                const next = { ...byLang() };
                next[nextLang] = next[lang];
                delete next[lang];
                return update(next);
              }}
            />
            <PreferenceSelect
              label={`Formatter for ${lang}`}
              value={byLang()[lang]}
              class="w-40"
              choices={FORMATTERS}
              onChange={(formatter) =>
                update({ ...byLang(), [lang]: formatter })
              }
            />
            <Button
              type="button"
              variant="destructive"
              size="icon"
              aria-label={`Remove ${lang} override`}
              title="Remove override"
              onClick={() => {
                const next = { ...byLang() };
                delete next[lang];
                void update(next).catch(() => {});
              }}
            >
              <Icon icon={Delete02Icon} size={14} strokeWidth={1.75} />
            </Button>
          </div>
        )}
      </For>
    </>
  );
}

function NumberRow(props: {
  label: string;
  description: string;
  value: number;
  min: number;
  max: number;
  step: number;
  unit: string;
  onCommit: (value: number) => Promise<void>;
}) {
  return (
    <SettingRow label={props.label} description={props.description}>
      <div class="flex items-center gap-2">
        <PreferenceInput
          label={props.label}
          type="number"
          class={`w-20 ${NUMBER_INPUT}`}
          value={String(props.value)}
          min={props.min}
          max={props.max}
          step={props.step}
          normalize={(value) => {
            const number = Number(value);
            return Number.isFinite(number)
              ? String(
                  Math.min(props.max, Math.max(props.min, Math.round(number))),
                )
              : String(props.value);
          }}
          onCommit={(value) => props.onCommit(Number(value))}
        />
        <span class="text-[11px] text-muted-foreground">{props.unit}</span>
      </div>
    </SettingRow>
  );
}
