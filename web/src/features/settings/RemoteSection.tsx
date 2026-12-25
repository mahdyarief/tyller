import type { WorkspaceView_Serialize } from "@/core/bindings";
import {
  commands,
  type PairingInfo,
  type RemoteAccessInfo_Serialize,
} from "@/core/commands";
import {
  getRemoteContext,
  hasFullAccess,
  isRemoteWorkspace,
} from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { writeClipboardText } from "@/core/textClipboard";
import { relayDeviceId } from "@/features/spaces/lib/windows";
import { DeviceList } from "@/features/web-remote/DeviceList";
import {
  type RemoteBindChoice,
  readRemoteOptions,
  writeRemoteOptions,
} from "@/features/web-remote/lastOptions";
import {
  addOtherHost,
  type OtherHost,
  openOtherHost,
  readOtherHosts,
  removeOtherHost,
  writeOtherHosts,
} from "@/features/web-remote/otherHosts";
import { Button } from "@/ui/button";
import { Input } from "@/ui/input";
import { Select } from "@/ui/select";
import { Switch } from "@/ui/switch";
import { toast } from "@/ui/toast";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Copy01Icon,
  Delete02Icon,
  LinkSquare02Icon,
} from "@hugeicons/core-free-icons";
import { createSignal, For, onCleanup, Show } from "solid-js";
import {
  describeError,
  OnOff,
  SectionHeader,
  SettingGroup,
  SettingRow,
  SettingsError,
} from "./form";
import { RowActions } from "./RowActions";
import { NUMBER_INPUT } from "./preferences/controls";

type AuditEntry = {
  timestampMs: number;
  deviceId: string;
  deviceName: string;
  cmd: string;
  class: string;
};

const BIND_LABEL: Record<RemoteBindChoice, string> = {
  loopback: "This computer only",
  tailscale: "Tailscale",
  all: "All interfaces",
};

const BIND_HINT: Record<RemoteBindChoice, string> = {
  loopback: "Only this computer can reach it.",
  tailscale: "Encrypted by Tailscale.",
  all: "Everyone on the local network can reach it.",
};

function CopyButton(props: { text: string; label: string; of?: string }) {
  const [copied, setCopied] = createSignal(false);
  return (
    <Button
      variant="outline"
      aria-label={
        props.of && `${copied() ? "Copied" : props.label} ${props.of}`
      }
      onClick={() =>
        void writeClipboardText(props.text).then(
          () => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          },
          () => toast.error("Could not copy"),
        )
      }
    >
      {copied() ? "Copied" : props.label}
    </Button>
  );
}

/**
 * Remote access: the listener, its pairings and the devices that may watch,
 * or type, into this machine's terminals. The listener stays on the desktop.
 * A browser with full access may change or delete other devices, never its
 * own; without full access the device list is read-only.
 */
export function RemoteSection() {
  const [info, setInfo] = createSignal<RemoteAccessInfo_Serialize | null>(null);
  const [audit, setAudit] = createSignal<AuditEntry[]>([]);
  const [pairing, setPairing] = createSignal<PairingInfo | null>(null);
  // The last start, so the form matches what the status bar would turn on.
  const last = readRemoteOptions();
  const [bind, setBind] = createSignal<RemoteBindChoice>(last.bind);
  const [port, setPort] = createSignal(last.port);
  const [plainLan, setPlainLan] = createSignal(last.allowPlainLan);
  const [https, setHttps] = createSignal(last.https);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const refresh = async () => {
    try {
      const [status, entries] = await Promise.all([
        commands.remoteAccessStatus(),
        invoke<AuditEntry[]>("remote_audit_log").catch(() => []),
      ]);
      setInfo(status);
      setAudit(entries);
      if (status.bind) setBind(status.bind as RemoteBindChoice);
      if (status.port) setPort(status.port);
    } catch (failure) {
      setError(describeError(failure));
    }
  };
  void refresh();
  const unlisten = listen<RemoteAccessInfo_Serialize>(
    "tyller:remote-access",
    (event) => setInfo(event.payload),
  );
  onCleanup(
    () =>
      void unlisten.then(
        (stop) => stop(),
        () => undefined,
      ),
  );

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await refresh();
    } catch (failure) {
      setError(describeError(failure));
    } finally {
      setBusy(false);
    }
  };

  const start = () =>
    run(async () => {
      const options = {
        bind: bind(),
        port: port(),
        allowPlainLan: plainLan(),
        https: https() && bind() === "tailscale",
      };
      await commands.remoteAccessStart(
        options.bind,
        options.port,
        options.allowPlainLan,
        options.https,
      );
      writeRemoteOptions(options);
    });
  const stop = () => {
    setPairing(null);
    return run(() => commands.remoteAccessStop());
  };
  const pair = () =>
    run(async () => setPairing(await commands.remotePairingStart()));
  // A browser with full access may pair a device and manage other devices;
  // the listener stays on the desktop, and its own row has no controls.
  const browser = isRemoteWorkspace();
  const context = browser ? getRemoteContext() : null;
  const fullAccess = hasFullAccess();
  const running = () => info()?.running === true;
  const workspace = useTopic("workspace") as {
    value?: WorkspaceView_Serialize;
  };
  // A running listener keeps its options, and a browser never changes them.
  const fixed = () => browser || running();
  // What the host reports, not this browser's own last choice.
  const known = () => !browser || info() !== null;
  const secure = () => {
    const current = info();
    if (!running() || !current) return https();
    return current.https;
  };
  const behindProxy = () =>
    !secure() && info()?.urls[0]?.startsWith("https://") === true;

  return (
    <div class="flex flex-col gap-5">
      <SectionHeader
        title="Remote access"
        description="Use this computer's terminals from a browser, over Tailscale or the local network."
      />
      <SettingsError message={error() ?? ""} />

      <SettingGroup
        title="Server"
        note={
          browser
            ? context?.session.headless === true
              ? "Set by the options Tyller was started with."
              : "Change this in the Tyller window."
            : running()
              ? "Turn remote access off to change the network, port or HTTPS."
              : "Nothing listens until you turn it on."
        }
        action={
          <div class="flex items-center gap-3 text-xs">
            <span
              class={
                running()
                  ? "text-emerald-700 dark:text-emerald-400"
                  : "text-muted-foreground"
              }
            >
              {!known()
                ? "…"
                : running()
                  ? `On · ${info()?.viewers ?? 0} ${info()?.viewers === 1 ? "viewer" : "viewers"}`
                  : "Off"}
            </span>
            <Show when={!browser}>
              <Switch
                aria-label="Remote access"
                checked={running()}
                disabled={busy()}
                onCheckedChange={(next) => void (next ? start() : stop())}
              />
            </Show>
          </div>
        }
      >
        <Show when={running() && info()}>
          <SettingRow
            label="Address"
            description="Open it on another device in the same network."
            below
          >
            <div class="flex min-w-0 flex-col items-end gap-1.5 max-md:flex-1 max-md:items-stretch">
              <For each={info()?.urls} fallback="—">
                {(url) => (
                  <div class="flex min-w-0 items-center justify-between gap-2">
                    <span class="min-w-0 break-all select-text">{url}</span>
                    <CopyButton text={url} label="Copy" of={url} />
                  </div>
                )}
              </For>
            </div>
          </SettingRow>
        </Show>
        <SettingRow
          label="Network"
          description={known() ? BIND_HINT[bind()] : undefined}
        >
          <Show when={!fixed()} fallback={known() ? BIND_LABEL[bind()] : "—"}>
            <Select<RemoteBindChoice>
              label="Network"
              value={bind()}
              options={(Object.keys(BIND_LABEL) as RemoteBindChoice[]).map(
                (id) => ({ value: id, label: BIND_LABEL[id] }),
              )}
              onChange={setBind}
              class="w-48"
            />
          </Show>
        </SettingRow>
        <SettingRow
          label="Port"
          description={fixed() ? undefined : "Tyller uses 7681 by default."}
        >
          <Show when={!fixed()} fallback={known() ? port() : "—"}>
            <Input
              type="number"
              min={1}
              max={65535}
              value={port()}
              disabled={busy()}
              aria-label="Port"
              onChange={(e) => setPort(Number(e.currentTarget.value) || 7681)}
              class={`w-24 ${NUMBER_INPUT}`}
            />
          </Show>
        </SettingRow>
        <Show when={fixed() || bind() === "tailscale"}>
          <SettingRow
            label="HTTPS"
            description={
              fixed()
                ? behindProxy()
                  ? "The address goes through a proxy that adds HTTPS."
                  : undefined
                : "Through tailscale serve on port 443. Refused if serve is already in use."
            }
          >
            <Show
              when={!fixed()}
              fallback={known() ? <OnOff on={secure()} /> : "—"}
            >
              <Switch
                aria-label="Use HTTPS"
                checked={https()}
                disabled={busy()}
                onCheckedChange={setHttps}
              />
            </Show>
          </SettingRow>
        </Show>
        <Show when={known() && bind() === "all"}>
          <SettingRow
            label="Allow plain HTTP on the local network"
            description="Needed for all interfaces: others on the network can read plain HTTP."
          >
            <Show
              when={!fixed()}
              fallback={<OnOff on={info()?.allowPlainLan === true} />}
            >
              <Switch
                aria-label="Allow plain HTTP on the local network"
                checked={plainLan()}
                disabled={busy()}
                onCheckedChange={setPlainLan}
              />
            </Show>
          </SettingRow>
        </Show>
      </SettingGroup>

      <DeviceList
        class=""
        bridge={{ invoke }}
        spaces={workspace.value?.spaces ?? []}
        selfDeviceId={context ? relayDeviceId(context.session.label) : null}
        readOnly={browser && !fullAccess}
        refreshOn={info}
        note={
          browser && !fullAccess
            ? "Changing devices needs full access."
            : "Revoke ends the device's session at once; it must pair again to come back."
        }
        action={
          <Button
            variant="outline"
            disabled={!running() || busy()}
            onClick={() => void pair()}
          >
            {pairing() ? "New code" : "Pair a device"}
          </Button>
        }
      >
        <Show when={pairing()}>
          {(p) => (
            <SettingRow
              label={
                <>
                  Pairing code{" "}
                  <span class="font-mono select-text">{p().code}</span>
                </>
              }
              description={`Works once, for ${Math.round(p().expiresInSec / 60)} minutes. Open the link on the new device and name it.`}
              below
            >
              <div class="flex min-w-0 items-center gap-2">
                <span class="min-w-0 text-[11px] break-all text-muted-foreground select-text">
                  {p().url}
                </span>
                <CopyButton text={p().url} label="Copy link" />
              </div>
            </SettingRow>
          )}
        </Show>
      </DeviceList>

      <Show when={browser}>
        <OtherHostsInBrowser />
      </Show>

      <Show when={audit().length > 0}>
        <SettingGroup title="Recent remote commands">
          <div class="max-h-44 overflow-y-auto px-3 py-2 text-[11px]">
            <For each={audit().slice(0, 50)}>
              {(entry) => (
                <div class="flex flex-wrap items-baseline justify-between gap-x-3 py-0.5 text-muted-foreground">
                  <span class="font-mono break-all text-foreground">
                    {entry.cmd}
                  </span>
                  <span>
                    {entry.deviceName} · {entry.class} ·{" "}
                    {new Date(entry.timestampMs).toLocaleString()}
                  </span>
                </div>
              )}
            </For>
          </div>
        </SettingGroup>
      </Show>
    </div>
  );
}

export function OtherHostsInBrowser() {
  const [hosts, setHosts] = createSignal<OtherHost[]>(readOtherHosts());
  const [address, setAddress] = createSignal("");
  const [label, setLabel] = createSignal("");

  const save = (next: OtherHost[]) => {
    writeOtherHosts(next);
    setHosts(next);
  };
  const add = () => {
    const result = addOtherHost(
      hosts(),
      address(),
      label(),
      window.location.origin,
    );
    if (!result.ok) {
      toast.error(result.error);
      return;
    }
    save(result.hosts);
    setAddress("");
    setLabel("");
  };

  return (
    <SettingGroup
      title="Other Tyller hosts"
      note="Kept in this browser only. Each host pairs separately."
    >
      <For each={hosts()}>
        {(host) => (
          <SettingRow
            label={host.label ?? host.origin}
            description={host.label ? host.origin : undefined}
          >
            <div class="flex items-center gap-2">
              <RowActions
                label={host.label ?? host.origin}
                actions={[
                  {
                    label: "Open",
                    icon: LinkSquare02Icon,
                    select: () => openOtherHost(host.origin),
                  },
                  {
                    label: "Copy address",
                    icon: Copy01Icon,
                    select: () =>
                      void writeClipboardText(host.origin).catch(() =>
                        toast.error("Could not copy"),
                      ),
                  },
                  {
                    label: "Remove",
                    icon: Delete02Icon,
                    destructive: true,
                    select: () => save(removeOtherHost(hosts(), host.origin)),
                  },
                ]}
              >
                <Button
                  variant="outline"
                  onClick={() => openOtherHost(host.origin)}
                >
                  Open
                </Button>
                <Button
                  variant="destructive"
                  onClick={() => save(removeOtherHost(hosts(), host.origin))}
                >
                  Remove
                </Button>
              </RowActions>
            </div>
          </SettingRow>
        )}
      </For>
      <form
        class="flex flex-wrap items-center gap-2 px-3 py-2"
        onSubmit={(event) => {
          event.preventDefault();
          add();
        }}
      >
        <Input
          aria-label="Host address"
          placeholder="https://name.tailnet.ts.net"
          class="min-w-0 flex-1 basis-60"
          value={address()}
          onInput={(e) => setAddress(e.currentTarget.value)}
          onChange={(e) => setAddress(e.currentTarget.value)}
        />
        <Input
          aria-label="Label"
          placeholder="Label (optional)"
          class="min-w-0 flex-1 basis-32"
          value={label()}
          onInput={(e) => setLabel(e.currentTarget.value)}
          onChange={(e) => setLabel(e.currentTarget.value)}
        />
        <Button type="submit" disabled={!address().trim()}>
          Add
        </Button>
      </form>
    </SettingGroup>
  );
}
