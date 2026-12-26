import { commands, type SettingsPatch_Deserialize, type ShellInfo, type WslDistro } from "@/core/commands";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import type { OsNotificationResult } from "@/features/agents";
import { isEnabled } from "@tauri-apps/plugin-autostart";
import { createSignal, onSettled } from "solid-js";
import { useSettings } from "./SettingsForm";

export type NotificationTestState =
  | OsNotificationResult
  | "idle"
  | "waiting"
  | "sending";

export function createGeneralSettings() {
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
  return {
    prefs,
    update,
    zoomValue,
    settings,
    shells,
    wslDistros,
    workspaceChoices,
    notificationPending,
    notificationTest,
    testNotification,
    setNotificationTest,
    remote,
    autostartBusy,
    get autostartChanged() { return autostartChanged; },
    set autostartChanged(value: typeof autostartChanged) { autostartChanged = value; },
    setAutostartBusy,
  };
}
