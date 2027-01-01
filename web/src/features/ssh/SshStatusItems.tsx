import { cn } from "@/core/utils";
import { Icon } from "@/ui/icon";
import { type MenuAction, MenuActions, statusMenuClass } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { toast } from "@/ui/toast";
import { ServerStack03Icon } from "@hugeicons/core-free-icons";
import { Show } from "solid-js";
import {
  describeState,
  openSshPicker,
  type RemoteState,
  type StateTone,
  showSshLog,
  sshConnect,
  sshDisconnect,
  sshHosts,
  sshSummary,
  startSshState,
} from "./connections";

const TONE_DOT: Record<StateTone, string> = {
  busy: "bg-sky-500 animate-pulse",
  ok: "bg-emerald-500",
  warn: "bg-amber-500",
  error: "bg-red-500",
};

/** A connection's face: a dot for the tone, the host, the state. */
export function SshStatusLabel(props: { host: string; state: RemoteState }) {
  const shown = () => describeState(props.state);
  return (
    <span
      class="flex min-w-0 items-center gap-1.5 text-[11px] text-muted-foreground"
      title={
        shown().detail
          ? `${props.host}: ${shown().label} ${shown().detail}`
          : `${props.host}: ${shown().label}`
      }
      data-tone={shown().tone}
    >
      <span class={cn("size-1.5 shrink-0 rounded-full", TONE_DOT[shown().tone])} />
      <span class="max-w-28 truncate">SSH: {props.host}</span>
      <span class={shown().tone === "error" ? "text-destructive" : undefined}>
        {shown().label}
      </span>
    </span>
  );
}

/** One status bar item for SSH: its menu lists every connection (state,
 * Reconnect, Disconnect, Show log) and connects to a new host. */
export function SshStatusItems() {
  startSshState();
  const summary = () => sshSummary(sshHosts());
  const only = () => (summary().shown.length === 1 ? summary().shown[0] : null);
  const report = (host: string) => (e: unknown) =>
    toast.error(`SSH: ${host}`, { description: String(e) });
  const actions = (): MenuAction[] => [
    ...(summary().shown.length === 0
      ? [{ label: "No SSH connections", disabled: true }]
      : summary().shown.map(([host, state]): MenuAction => {
          const shown = describeState(state);
          return {
            id: `host:${host}`,
            label: `SSH: ${host} · ${shown.label}`,
            content: () => <SshStatusLabel host={host} state={state} />,
            submenuClass: `[--menu-content-min-width:12rem] max-w-80 ${statusMenuClass}`,
            submenu: [
              {
                label: shown.detail ? `${host}: ${shown.detail}` : host,
                kind: "label",
                class: "select-text text-[11px] font-normal",
              },
              { label: "sep-1", kind: "separator" },
              {
                label: state.state === "ready" ? "Reconnect" : "Connect now",
                select: () => void sshConnect(host).catch(report(host)),
              },
              {
                label: "Disconnect",
                select: () => void sshDisconnect(host).catch(report(host)),
              },
              { label: "sep-2", kind: "separator" },
              { label: "Show log", select: () => showSshLog(host) },
            ],
          };
        })),
    { label: "sep", kind: "separator" },
    { label: "Connect to SSH Host...", icon: ServerStack03Icon, select: openSshPicker },
  ];
  return (
    <DropdownMenu
      label="SSH connections"
      side="top"
      align="start"
      class={`max-w-80 [--menu-content-min-width:14rem] ${statusMenuClass}`}
      trigger={(trigger) => (
        <button
          type="button"
          data-status-icon=""
          title="SSH connections"
          aria-haspopup="menu"
          aria-expanded={trigger.open() ? "true" : "false"}
          aria-controls={trigger.open() ? trigger.id : undefined}
          id={trigger.triggerId}
          onKeyDown={trigger.onKeyDown}
          onClick={trigger.toggle}
          class="flex h-6 shrink-0 items-center gap-1 rounded-md px-1.5 text-[11px] text-muted-foreground outline-none focus-visible:inset-ring-2 focus-visible:inset-ring-koma-accent hover:bg-accent hover:text-foreground aria-expanded:bg-accent aria-expanded:text-foreground"
        >
          <Show
            when={only()}
            fallback={
              <span class="flex items-center gap-1.5">
                <Show
                  when={summary().tone}
                  fallback={<Icon icon={ServerStack03Icon} size={12} strokeWidth={1.75} />}
                >
                  {(tone) => (
                    <span
                      data-tone={tone()}
                      class={cn("size-1.5 shrink-0 rounded-full", TONE_DOT[tone()])}
                    />
                  )}
                </Show>
                <span class={summary().shown.length ? "" : "max-md:sr-only"}>
                  {summary().shown.length === 0
                    ? "SSH"
                    : `SSH: ${summary().shown.length} hosts`}
                </span>
              </span>
            }
          >
            {(entry) => <SshStatusLabel host={entry()[0]} state={entry()[1]} />}
          </Show>
        </button>
      )}
    >
      {() => <MenuActions actions={actions} />}
    </DropdownMenu>
  );
}
