import {
  commands,
  type SettingsPatch_Deserialize,
  type ShellInfo,
  type ThemePref,
  type WslDistro,
} from "@/core/commands";
import { dyPrefs, setDyPref } from "@/core/dyPrefs";
import { IS_MAC } from "@/core/platform";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import type { OsNotificationResult } from "@/features/agents";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import { Switch } from "@/ui/switch";
import {
  ComputerIcon,
  Moon02Icon,
  Sun03Icon,
} from "@hugeicons/core-free-icons";
import { disable, enable, isEnabled } from "@tauri-apps/plugin-autostart";
import { createSignal, For, lazy, onSettled, Show } from "solid-js";
import {
  OnOff,
  SectionHeader,
  SettingGroup,
  SettingRow,
  SLIDERS,
  useSettings,
} from "./form";
import {
  NUMBER_INPUT,
  PreferenceInput,
  PreferenceSelect,
  ToggleRow,
} from "./preferences/controls";

const Slider = lazy(() => import("@/ui/Slider"), { export: "Slider" });
const ResumeAgents = lazy(() =>
  import("./ResumeAgents").then((m) => ({ default: m.ResumeAgents })),
);
const BackgroundTerminalsRow = lazy(() =>
  import("./BackgroundTerminalsRow").then((m) => ({
    default: m.BackgroundTerminalsRow,
  })),
);

const APPEARANCE = [
  ["system", "System", ComputerIcon],
  ["light", "Light", Sun03Icon],
  ["dark", "Dark", Moon02Icon],
] as const satisfies readonly (readonly [
  ThemePref,
  string,
  typeof ComputerIcon,
])[];
const FONT_SIZES = [10, 12, 13, 14, 15, 16, 18, 20, 22, 24];
const SCROLLBACK = [500, 1000, 2000, 5000, 10000, 25000];
const LETTER_SPACINGS = [-4, -3, -2, -1, 0, 1, 2, 3, 4];
const SCROLL_SPEEDS = [0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4];

type NotificationTestState =
  | OsNotificationResult
  | "idle"
  | "waiting"
  | "sending";
const notificationTestInfo: Record<NotificationTestState, [string, string]> = {
  idle: ["Test in 2s", "Send a native test notification after two seconds"],
  waiting: [
    "Switch apps...",
    "Switch to another app to verify native delivery",
  ],
  sending: ["Sending...", "Send a native test notification after two seconds"],
  requested: ["Requested", "The native notification was requested"],
  denied: ["Blocked", "Notifications are disabled by the system"],
  failed: ["Failed", "Tyller could not request a native notification"],
};

export function GeneralSection() {
  const settings = useSettings();
  const remote = isRemoteWorkspace();
  const prefs = () => settings.prefs;
  const update = (patch: SettingsPatch_Deserialize) => settings.update(patch);
  const [shells, setShells] = createSignal<ShellInfo[]>([]);
  const [wslDistros, setWslDistros] = createSignal<WslDistro[]>([]);
  const [notificationTest, setNotificationTest] =
    createSignal<NotificationTestState>("idle");
  const [autostartBusy, setAutostartBusy] = createSignal(false);
  const notificationPending = () =>
    notificationTest() === "waiting" || notificationTest() === "sending";
  const zoomValue = () => prefs().zoomLevel ?? 1;
  let autostartChanged = false;

  onSettled(() => {
    let active = true;
    if (!remote) {
      void isEnabled()
        .then((enabled) => {
          if (active && !autostartChanged && enabled !== prefs().autostart) {
            void update({ autostart: enabled }).catch(() => {});
          }
        })
        .catch(() => {});
    }
    void commands
      .ptyListShells()
      .then((value) => {
        if (active) setShells(value);
      })
      .catch(() => {});
    void commands
      .wslListDistros()
      .then((value) => {
        if (active) setWslDistros(value);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  });

  const workspaceChoices = () => {
    const configured = prefs().defaultWorkspaceEnv;
    const choices: [string, string][] = [
      ["local", "Windows"],
      ...wslDistros().map(({ name }): [string, string] => [
        `wsl:${name}`,
        `WSL: ${name}`,
      ]),
    ];
    if (
      configured.startsWith("wsl:") &&
      !choices.some(([id]) => id === configured)
    ) {
      choices.push([configured, `${configured.slice(4)} (unavailable)`]);
    }
    return choices;
  };

  const testNotification = async () => {
    const sound = prefs().agentNotificationSound;
    setNotificationTest("waiting");
    await new Promise((resolve) => setTimeout(resolve, 2000));
    setNotificationTest("sending");
    try {
      const { testAgentOsNotification } = await import(
        "@/features/agents/lib/notify"
      );
      setNotificationTest(await testAgentOsNotification(sound));
    } catch {
      setNotificationTest("failed");
    }
  };

  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="General"
        description="Appearance, terminal, notifications and startup."
      />
      <SettingGroup title="Appearance">
        <SettingRow
          label="Mode"
          description="Themes and backgrounds are in the Themes tab."
        >
          <div class="hit-dense flex h-7 items-center rounded-md bg-muted/60 p-0.5">
            <For each={APPEARANCE}>
              {([mode, label, icon]) => (
                <button
                  type="button"
                  aria-pressed={prefs().theme === mode ? "true" : "false"}
                  onClick={() => void update({ theme: mode }).catch(() => {})}
                  class="hit-area relative flex h-6 items-center gap-1.5 rounded-[5px] px-2.5 text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/60 aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm dark:aria-pressed:bg-input"
                >
                  <Icon icon={icon} size={13} strokeWidth={1.75} />
                  {label}
                </button>
              )}
            </For>
          </div>
        </SettingRow>
        <div class={SLIDERS}>
          <Slider
            label="UI zoom level"
            min={0.5}
            max={2}
            step={0.05}
            value={zoomValue()}
            revision={prefs().revision}
            formatValue={(value) => `${Math.round(value * 100)}%`}
            onValueChange={(zoomLevel) =>
              settings.updateWithRevision({ zoomLevel })
            }
          />
        </div>
      </SettingGroup>

      <SettingGroup title="Explorer">
        <ToggleRow
          label="Show hidden files"
          description="Files and folders that start with a dot, in the explorer and in search."
          field="showHidden"
        />
        <ToggleRow
          label="Git decorations"
          description="Tint changed files and dim ignored ones in the explorer."
          field="explorerGitDecorations"
        />
        <SettingRow
          label="Git branch in the status bar"
          description="Branch, commits to push or pull, and changed files. Click it to switch branch."
        >
          <Switch
            aria-label="Git branch in the status bar"
            checked={dyPrefs().statusBarGitBranch}
            onCheckedChange={(v) => setDyPref("statusBarGitBranch", v)}
          />
        </SettingRow>
        <SettingRow
          label="Resource usage in the status bar"
          description="CPU and memory of the machine Tyller runs on, also when you use a browser."
        >
          <Switch
            aria-label="Resource usage in the status bar"
            checked={dyPrefs().statusBarResourceUsage}
            onCheckedChange={(v) => setDyPref("statusBarResourceUsage", v)}
          />
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="Live Server">
        <SettingRow
          label="Base port"
          description="A served folder takes this port or the next free one."
        >
          <Input
            type="number"
            min={1024}
            max={65535}
            step={1}
            value={dyPrefs().liveServerBasePort}
            aria-label="Live Server base port"
            onChange={(e) => {
              const n = Math.round(Number(e.currentTarget.value));
              const port =
                Number.isFinite(n) && e.currentTarget.value.trim() !== ""
                  ? Math.min(65535, Math.max(1024, n))
                  : dyPrefs().liveServerBasePort;
              e.currentTarget.value = String(port);
              setDyPref("liveServerBasePort", port);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
            }}
            class={`w-24 ${NUMBER_INPUT}`}
          />
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="Terminal">
        <SettingRow
          label="Terminal renderer"
          description="Tries WebGPU, WebGL, then Canvas 2D. For new terminals."
        >
          <PreferenceSelect
            label="Terminal renderer"
            class="w-36"
            value={prefs().terminalRenderer}
            choices={[
              ["auto", "Automatic"],
              ["webgpu", "WebGPU"],
              ["webgl", "WebGL"],
            ]}
            onChange={(terminalRenderer) => update({ terminalRenderer })}
          />
        </SettingRow>
        <ToggleRow
          label="Smart Ctrl+C copy"
          description="Copies while text is selected; otherwise Ctrl+C stops the program."
          field="smartCopyPaste"
        />
        <ToggleRow
          label="Screen reader support"
          description="Terminal output as text. Page Up and Page Down browse its history."
          field="terminalScreenReader"
        />
        <ToggleRow
          label="Cursor blinking"
          description="Off uses less CPU when idle."
          field="terminalCursorBlink"
        />
        <SettingRow
          label="Cursor style"
          description="Shape of the terminal cursor."
        >
          <PreferenceSelect
            label="Cursor style"
            value={prefs().terminalCursorStyle}
            choices={[
              ["bar", "Bar"],
              ["block", "Block"],
              ["underline", "Underline"],
            ]}
            onChange={(terminalCursorStyle) => update({ terminalCursorStyle })}
          />
        </SettingRow>
        <SettingRow
          label="Font family"
          description="Leave blank to use an installed Nerd Font when there is one."
        >
          <PreferenceInput
            label="Font family"
            class="w-48"
            value={prefs().terminalFontFamily}
            placeholder="Auto-detect"
            normalize={(value) => value.trim()}
            onCommit={(terminalFontFamily) =>
              settings.update({ terminalFontFamily })
            }
          />
        </SettingRow>
        <SettingRow
          label="Font weight"
          description="Thickness of terminal characters."
        >
          <PreferenceSelect
            label="Font weight"
            value={prefs().terminalFontWeight}
            choices={[
              ["normal", "Normal"],
              ["500", "Medium"],
              ["600", "Semi-Bold"],
              ["bold", "Bold"],
            ]}
            onChange={(terminalFontWeight) => update({ terminalFontWeight })}
          />
        </SettingRow>
        <SettingRow
          label="Integrated terminal shell"
          description={
            shells().find((shell) => shell.path === prefs().terminalShell)
              ?.integrated === false
              ? "Command blocks and directory tracking are unavailable for this shell."
              : wslDistros().length > 0
                ? "For new tabs. WSL spaces use the login shell of the distro."
                : "For new tabs. Existing tabs keep their shell."
          }
        >
          <PreferenceSelect
            label="Integrated terminal shell"
            class="w-40"
            value={prefs().terminalShell}
            choices={[
              ["", "Auto"],
              ...shells().map((shell) => [shell.path, shell.name] as const),
            ]}
            onChange={(terminalShell) => update({ terminalShell })}
          />
        </SettingRow>
        <Show
          when={
            wslDistros().length > 0 || prefs().defaultWorkspaceEnv !== "local"
          }
        >
          <SettingRow
            label="Workspace environment"
            description="Where new spaces run. Existing spaces keep theirs."
          >
            <PreferenceSelect
              label="Workspace environment"
              class="w-40"
              value={prefs().defaultWorkspaceEnv}
              choices={workspaceChoices()}
              onChange={(defaultWorkspaceEnv) =>
                update({ defaultWorkspaceEnv })
              }
            />
          </SettingRow>
        </Show>
        <SettingRow
          label="Letter spacing"
          description="Extra space between characters. Negative values tighten Nerd Fonts."
        >
          <PreferenceSelect
            label="Letter spacing"
            value={prefs().terminalLetterSpacing ?? 0}
            choices={LETTER_SPACINGS.map((value) => [
              value,
              `${value > 0 ? "+" : ""}${value} px`,
            ])}
            onChange={(terminalLetterSpacing) =>
              update({ terminalLetterSpacing })
            }
          />
        </SettingRow>
        <SettingRow label="Font size" description="Terminal text size.">
          <PreferenceSelect
            label="Font size"
            value={prefs().terminalFontSize ?? 14}
            choices={FONT_SIZES.map((size) => [size, `${size} px`])}
            onChange={(terminalFontSize) => update({ terminalFontSize })}
          />
        </SettingRow>
        <SettingRow
          label="Scrollback"
          description="Lines of history per terminal. About 3 KB of memory per line."
        >
          <PreferenceSelect
            label="Scrollback"
            class="w-36"
            value={prefs().terminalScrollback}
            choices={SCROLLBACK.map((lines) => [
              lines,
              `${lines.toLocaleString()} lines`,
            ])}
            onChange={(terminalScrollback) => update({ terminalScrollback })}
          />
        </SettingRow>
        <Show when={IS_MAC}>
          <SettingRow
            label="Option as Alt"
            description="Send Option as Alt (Meta). Keys follow their place on a US keyboard."
          >
            <PreferenceSelect
              label="Option as Alt"
              class="w-36"
              value={prefs().terminalMacOptionAsAlt}
              choices={[
                ["off", "Off"],
                ["left", "Left Option"],
                ["right", "Right Option"],
                ["both", "Both"],
              ]}
              onChange={(terminalMacOptionAsAlt) =>
                update({ terminalMacOptionAsAlt })
              }
            />
          </SettingRow>
        </Show>
        <SettingRow
          label="Scroll speed"
          description="Lines per movement of the wheel or trackpad."
        >
          <PreferenceSelect
            label="Scroll speed"
            value={prefs().terminalScrollSpeed ?? 1}
            choices={[
              ...new Set([...SCROLL_SPEEDS, prefs().terminalScrollSpeed ?? 1]),
            ]
              .sort((a, b) => a - b)
              .map((value) => [value, `${value}x`])}
            onChange={(terminalScrollSpeed) => update({ terminalScrollSpeed })}
          />
        </SettingRow>
        <ToggleRow
          label="Confirm before killing a running process"
          description="Ask before a tab closes or Tyller quits while a command still runs."
          field="confirmCloseRunningTerminal"
        />
        <BackgroundTerminalsRow Switch={Switch} />
        <ResumeAgents />
        <ToggleRow
          label="Paste into the terminal without a prompt"
          description="In a browser, Ctrl+V and Cmd+V paste at once. Off, Tyller asks for the clipboard."
          field="terminalPasteWithoutPrompt"
        />
      </SettingGroup>

      <SettingGroup title="Agents">
        <SettingRow
          label="Coding agent notifications"
          description="When one needs you or finishes; in-app while Tyller is in use."
        >
          <div class="flex items-center gap-2">
            <Button
              type="button"
              variant="outline"
              disabled={!prefs().agentNotifications || notificationPending()}
              title={notificationTestInfo[notificationTest()][1]}
              onClick={() => void testNotification()}
            >
              {notificationTestInfo[notificationTest()][0]}
            </Button>
            <Switch
              aria-label="Coding agent notifications"
              checked={prefs().agentNotifications}
              disabled={notificationPending()}
              onCheckedChange={(agentNotifications) => {
                setNotificationTest("idle");
                void update({ agentNotifications }).catch(() => {});
              }}
            />
          </div>
        </SettingRow>
        <ToggleRow
          label="Notification sound"
          description="Play a sound with agent notifications."
          field="agentNotificationSound"
          disabled={!prefs().agentNotifications}
        />
      </SettingGroup>

      <SettingGroup title="Startup">
        <SettingRow
          label="Launch at login"
          description={
            remote
              ? "Set this in the Tyller window; a headless host starts from its service."
              : "Open Tyller automatically when you sign in."
          }
        >
          <Show when={!remote} fallback={<OnOff on={prefs().autostart} />}>
            <Switch
              aria-label="Launch at login"
              checked={prefs().autostart}
              disabled={autostartBusy()}
              onCheckedChange={(autostart) => {
                autostartChanged = true;
                setAutostartBusy(true);
                settings.submit(async () => {
                  try {
                    await (autostart ? enable() : disable());
                    await settings.update({ autostart }, undefined, null);
                  } finally {
                    setAutostartBusy(false);
                  }
                });
              }}
            />
          </Show>
        </SettingRow>
        <ToggleRow
          label="Restore window position & size"
          description="Reopen the main window where you left it. Applies on the next launch."
          field="restoreWindowState"
        />
      </SettingGroup>
    </div>
  );
}
