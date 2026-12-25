import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { writeClipboardText } from "@/core/textClipboard";
import { portPresetLabel } from "@/features/preview/lib/portPresets";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { remoteProxyUrl } from "@/features/preview/lib/previewUrl";
import { useLiveServerStore, liveServerName } from "@/features/live-server/liveServer";
import { Icon } from "@/ui/Icon";
import { MenuItem, MenuLabel, MenuSeparator, statusMenuClass } from "@/ui/menu-items";
import { DropdownMenu } from "@/ui/menu-popup";
import { toast } from "@/ui/toast";
import { dedupeDevServers, type DevServer } from "./lib/devServers";
import {
  Copy01Icon,
  Globe02Icon,
  LinkSquare02Icon,
  StopCircleIcon,
  Wifi01Icon,
} from "@hugeicons/core-free-icons";
import { createEffect, createMemo, For, Show } from "solid-js";

export function DevServersPill(props: {
  devServers?: readonly (string | DevServer)[];
  onOpenUrl?(url: string): void;
  onError?(error: unknown): void;
}) {
  const servers = createMemo(() => dedupeDevServers(props.devServers ?? []));
  const liveServers = useLiveServerStore.servers;
  const entries = createMemo(() => {
    const out: Array<{
      key: string;
      port: number;
      url: string;
      label: string;
      remoteHost: string | null;
      live?: {
        lanUrls: readonly string[];
        onShare: (lan: boolean) => void;
        onStop: () => void;
      };
    }> = [];
    const { start, stop } = useLiveServerStore.getState();
    for (const s of liveServers()) {
      out.push({
        key: `live:${s.id}`,
        port: s.port,
        url: s.url,
        label: `localhost:${s.port} · Live Server: ${liveServerName(s)}`,
        remoteHost: null,
        live: {
          lanUrls: s.lanUrls,
          onShare: (lan) => void start(s.root, { lan, workspace: s.workspace }).catch((e) => props.onError?.(e)),
          onStop: () => void stop(s.id).catch((e) => props.onError?.(e)),
        },
      });
    }
    for (const s of servers()) {
      if (s.host === null && out.some((o) => o.port === s.port)) continue;
      out.push({
        key: `${s.host ?? ""}:${s.port}`,
        port: s.port,
        url: s.url,
        label: s.url.replace(/^https?:\/\//, "").replace(/\/$/, "") + (portPresetLabel(s.port) ? ` · ${portPresetLabel(s.port)}` : "") + (s.host ? ` on ${s.host}` : ""),
        remoteHost: s.host,
      });
    }
    return out;
  });

  createEffect(entries, (list) => {
    if (isRemoteWorkspace()) return;
    const ports = Array.from(new Set(list.filter((s) => s.remoteHost === null).map((s) => s.port)));
    void invoke("remote_report_ports", { ports }).catch(() => {});
  });

  const copy = (url: string) => {
    void writeClipboardText(url).then(
      () => toast.success("Address copied"),
      (e) => toast.error(String(e)),
    );
  };
  const open = (url: string) => {
    const target = isRemoteWorkspace() ? remoteProxyUrl(url) : url;
    if (props.onOpenUrl) {
      props.onOpenUrl(target);
      return;
    }
    void openUrl(target).catch((e) => props.onError?.(e));
  };

  const title = () =>
    entries().length === 1
      ? `Server: ${entries()[0].label}`
      : `${entries().length} servers`;

  return (
    <Show when={entries().length}>
      <DropdownMenu
        class={`max-w-80 [--menu-content-min-width:14rem] ${statusMenuClass}`}
        label={title()}
        side="top"
        align="start"
        trigger={({ id, triggerId, open: isOpen, toggle, onKeyDown }) => (
          <button
            id={triggerId}
            type="button"
            aria-haspopup="menu"
            aria-expanded={isOpen() ? "true" : "false"}
            aria-controls={isOpen() ? id : undefined}
            aria-label={title()}
            title={title()}
            onClick={toggle}
            onKeyDown={onKeyDown}
            class="tyller-pill-in flex h-6 shrink-0 items-center gap-1.5 rounded-md px-1.5 text-[11px] text-muted-foreground tabular-nums outline-none hover:bg-accent hover:text-foreground aria-expanded:bg-accent aria-expanded:text-foreground"
          >
            <span class="size-1.5 shrink-0 rounded-full bg-emerald-500" />
            <span>:{entries()[0]?.port}</span>
            <Show when={entries().length > 1}>
              <span>+{entries().length - 1}</span>
            </Show>
          </button>
        )}
      >
        {() =>
          entries().map((entry, i) => {
            const remote = entry.remoteHost !== null;
            // A server's localhost is not this machine's.
            const why = remote
              ? `Runs on ${entry.remoteHost}; forward the port to open it here`
              : undefined;
            const shared = () => !!entry.live?.lanUrls.length;
            return (
              <>
                {i > 0 ? <MenuSeparator /> : null}
                <MenuLabel class="select-text text-[11px] font-normal">
                  {entry.label}
                </MenuLabel>
                <MenuItem disabled={remote} title={why} onSelect={() => open(entry.url)}>
                  <Icon icon={Globe02Icon} strokeWidth={1.75} />
                  Open in Preview
                </MenuItem>
                <MenuItem
                  disabled={remote}
                  title={why}
                  onSelect={() => void openUrl(entry.url).catch((e) => props.onError?.(e))}
                >
                  <Icon icon={LinkSquare02Icon} strokeWidth={1.75} />
                  Open in Browser
                </MenuItem>
                <MenuItem onSelect={() => copy(entry.url)}>
                  <Icon icon={Copy01Icon} strokeWidth={1.75} />
                  Copy Address
                </MenuItem>
                <Show when={entry.live}>
                  {(live) => (
                    <>
                      <For each={live().lanUrls}>
                        {(url) => (
                          <MenuItem onSelect={() => copy(url)}>
                            <Icon icon={Copy01Icon} strokeWidth={1.75} />
                            Copy {url.replace(/^https?:\/\//, "").replace(/\/$/, "")}
                          </MenuItem>
                        )}
                      </For>
                      <MenuItem
                        title={
                          shared()
                            ? "Only this computer can open it again"
                            : "Other devices on your network can open it, by IP address"
                        }
                        onSelect={() => live().onShare(!shared())}
                      >
                        <Icon icon={Wifi01Icon} strokeWidth={1.75} />
                        {shared() ? "Stop Sharing on Network" : "Share on Local Network"}
                      </MenuItem>
                      <MenuItem destructive onSelect={() => live().onStop()}>
                        <Icon icon={StopCircleIcon} strokeWidth={1.75} />
                        Stop Server
                      </MenuItem>
                    </>
                  )}
                </Show>
              </>
            );
          })
        }
      </DropdownMenu>
    </Show>
  );
}
