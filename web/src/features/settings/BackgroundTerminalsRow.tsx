import { useTopic } from "@/core/state";
import {
  type DetachedShell,
  type HostRowState,
  hostDetached,
  hostReattachDetached,
  hostRowText,
  hostStatus,
  hostStopAll,
  hostStopAllDetached,
  hostStopDetached,
  setHostEnabled,
} from "@/features/terminal/lib/host";
import { Button } from "@/ui/button";
import type { Switch } from "@/ui/switch";
import { toast } from "@/ui/toast";
import { createSignal, For, onSettled, Show } from "solid-js";
import { ROW, SettingRow, useSettings } from "./SettingsForm";

// `Switch` comes from the page: importing it here splits it into its own startup
// chunk and the settings window goes over its size budget.
export function BackgroundTerminalsRow(props: { Switch: typeof Switch }) {
  const settings = useSettings();
  const prefs = () => settings.prefs;
  const update = (patch: Parameters<typeof settings.update>[0]) =>
    settings.update(patch);
  const workspace = useTopic("workspace") as {
    value?: { activeId?: string | null };
  };
  const activeSpaceId = () => workspace.value?.activeId ?? null;
  const [host, setHost] = createSignal<HostRowState>({ kind: "loading" });
  const [detached, setDetached] = createSignal<DetachedShell[]>([]);

  async function refreshHost() {
    try {
      const status = await hostStatus();
      setHost({ kind: "ok", status });
      setDetached(status.running ? await hostDetached().catch(() => []) : []);
    } catch (error) {
      setHost({ kind: "error", message: String(error) });
      setDetached([]);
    }
  }

  async function toggleHost(value: boolean) {
    await update({ terminalHost: value }).catch(() => {});
    try {
      setHost({ kind: "ok", status: await setHostEnabled(value) });
      await refreshHost();
    } catch (error) {
      toast.error("Background terminals could not start", {
        description: `${String(error)} Terminals keep running inside Tyller.`,
      });
      await refreshHost();
    }
  }

  async function stopAllHosts() {
    try {
      const closed = await hostStopAll();
      toast.message(
        closed === 1 ? "Stopped 1 terminal" : `Stopped ${closed} terminals`,
      );
    } finally {
      await refreshHost();
    }
  }

  async function stopDetached(shell: DetachedShell) {
    const active =
      shell.activity === "running"
        ? " A foreground agent may be active."
        : " Activity is unknown; work may be interrupted.";
    if (
      !window.confirm(
        `Stop detached terminal ${shell.title ?? shell.id}?${active} This ends its shell and processes.`,
      )
    )
      return;
    try {
      await hostStopDetached(shell);
    } catch (error) {
      toast.error("Detached terminal could not be stopped", {
        description: String(error),
      });
    }
    await refreshHost();
  }

  async function reattachDetached(shell: DetachedShell) {
    try {
      await hostReattachDetached(shell, activeSpaceId());
      toast.message("Reattached terminal", {
        description: "The original shell session is open in the workspace.",
      });
      await refreshHost();
    } catch (error) {
      toast.error("Terminal could not be reattached", {
        description: String(error),
      });
      await refreshHost();
    }
  }

  async function stopAllDetached() {
    const shells = detached();
    if (!shells.length) return;
    const active = shells.filter(
      (shell) => shell.activity === "running",
    ).length;
    const risks = active
      ? `${active} show an active foreground agent`
      : "activity is unknown for every session";
    if (
      !window.confirm(
        `Stop all ${shells.length} detached terminals? ${risks}. This ends their shells and any running processes. Terminals shown in another window or browser are excluded.`,
      )
    )
      return;
    try {
      const stopped = await hostStopAllDetached(shells);
      toast.message(
        stopped === 1
          ? "Stopped 1 detached terminal"
          : `Stopped ${stopped} detached terminals`,
      );
    } catch (error) {
      toast.error("Detached terminals could not be stopped", {
        description: String(error),
      });
    }
    await refreshHost();
  }

  onSettled(() => {
    void refreshHost();
  });

  return (
    <>
      <SettingRow
        label="Background terminals"
        description="Shells survive a restart of Tyller. Off, they run inside it."
      >
        <div class="flex flex-wrap items-center gap-2">
          <span class="text-muted-foreground">{hostRowText(host())}</span>
          <Show
            when={
              host().kind === "ok" &&
              (host() as { kind: "ok"; status: { running: boolean } }).status
                .running
            }
          >
            <Button variant="destructive" onClick={() => void stopAllHosts()}>
              Stop all
            </Button>
          </Show>
          <props.Switch
            aria-label="Background terminals"
            checked={prefs().terminalHost}
            onCheckedChange={(value) => void toggleHost(value)}
          />
        </div>
      </SettingRow>
      <Show when={detached().length > 0}>
        <SettingRow
          label={`Detached terminals (${detached().length})`}
          description="Shells that no window or browser shows. Those in use elsewhere are hidden."
        >
          <Button variant="destructive" onClick={() => void stopAllDetached()}>
            Stop all detached ({detached().length})
          </Button>
        </SettingRow>
        <ul class="divide-y divide-border/60">
          <For each={detached()}>
            {(shell) => (
              <li class={ROW}>
                <span class="min-w-0 flex-1 basis-40 text-[11px] break-words text-muted-foreground">
                  {shell.title ?? `terminal ${shell.id}`}
                  {shell.cwd ? ` · ${shell.cwd}` : ""}
                  {shell.agent ? ` · ${shell.agent}` : ""} ·{" "}
                  {shell.activity === "running"
                    ? "process running"
                    : "activity unknown"}
                </span>
                <div class="flex items-center gap-2">
                  <Button
                    variant="outline"
                    onClick={() => void reattachDetached(shell)}
                  >
                    Reattach
                  </Button>
                  <Button
                    variant="destructive"
                    onClick={() => void stopDetached(shell)}
                  >
                    Stop
                  </Button>
                </div>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </>
  );
}
