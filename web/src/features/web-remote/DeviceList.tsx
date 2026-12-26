import type { Grant_Deserialize } from "@/core/bindings";
import { errorMessage } from "@/core/errorMessage";
import { ROW, SettingGroup } from "@/features/settings/SettingsForm";
import { RowActions } from "@/features/settings/RowActions";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Delete02Icon, Shield01Icon } from "@hugeicons/core-free-icons";
import {
  createEffect,
  createSignal,
  type Element,
  For,
  onCleanup,
  Show,
} from "solid-js";
import {
  type DeviceInventoryEntry,
  type OrchestrationGrant,
  orchestrationActions,
  remoteDeviceSetSpaces,
  remoteDevicesInventory,
  setOrchestrationGrant,
} from "./nativeAdmin";

const cliDecisionsHint =
  "Allows approving or denying CLI tool requests in this Space";
const appControlHint =
  "App gives full control of this computer: it turns on Type and Tabs too.";
const actionLabel = (action: keyof OrchestrationGrant) =>
  action === "cliDecisions"
    ? "CLI decisions"
    : action === "usageRead"
      ? "Usage read"
      : action === "usageQuota"
        ? "Usage quota"
        : action;

const GRANTS = [
  ["input", "Type"],
  ["tabs", "Tabs"],
  ["app", "App"],
] as const;

const CHECK = "flex min-h-7 min-w-0 items-center gap-2 pointer-coarse:min-h-11";

function rights(grant: DeviceInventoryEntry["grant"]) {
  if (grant.app && grant.input && grant.tabs) return "Full access";
  const able = GRANTS.filter(([key]) => grant[key]).map(([key]) =>
    key === "input"
      ? "type"
      : key === "tabs"
        ? "manage tabs"
        : "use the whole app",
  );
  return able.length ? `Can ${able.join(" and ")}` : "Can only watch";
}

/** Device times come from the store in seconds since the epoch. */
const seenAt = (seconds: number) =>
  seconds > 0
    ? `seen ${new Date(seconds * 1000).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit" })}`
    : "never seen";

/** The one list of paired devices: in the remote access pill and in Settings. */
export function DeviceList(props: {
  bridge: {
    invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  };
  /** Native workspace spaces, for per-device assignment. */
  spaces?: readonly { id: string; name: string }[];
  /** The browser's own device id: its row says This device and has no controls. */
  selfDeviceId?: string | null;
  /** Optional reactive key that reloads the list when it changes. */
  refreshOn?: () => unknown;
  /** Names, rights and times only, for a browser that may not change devices. */
  readOnly?: boolean;
  /** Shown right of the heading, under it, and above the first device. */
  action?: Element;
  note?: Element;
  children?: Element;
  class?: string;
}) {
  const [devices, setDevices] = createSignal<DeviceInventoryEntry[]>([]);
  const [deviceError, setDeviceError] = createSignal<string | null>(null);
  const [openDevice, setOpenDevice] = createSignal<string | null>(null);
  const [pendingRevoke, setPendingRevoke] = createSignal<{
    id: string;
    name: string;
    trigger?: HTMLElement;
  } | null>(null);
  const [grantTarget, setGrantTarget] = createSignal<{
    device: string;
    space: string;
  } | null>(null);
  const [savingGrant, setSavingGrant] = createSignal(false);

  const refreshDevices = async () => {
    try {
      // The inventory needs full access; the plain list does not.
      const next = props.readOnly
        ? await props.bridge.invoke<DeviceInventoryEntry[]>(
            "remote_devices_list",
          )
        : await remoteDevicesInventory();
      setDevices(Array.isArray(next) ? next : []);
      setDeviceError(null);
    } catch (err) {
      setDeviceError(errorMessage(err));
    }
  };

  void refreshDevices();
  const timer = setInterval(() => void refreshDevices(), 10000);
  onCleanup(() => clearInterval(timer));
  let seenRefresh: unknown;
  createEffect(
    () => props.refreshOn?.(),
    (key) => {
      // The first value is no change: the list was only just asked for.
      const changed = seenRefresh != null && key !== seenRefresh;
      seenRefresh = key;
      if (changed) void refreshDevices();
    },
  );

  const reloadAfterError = async (err: unknown) => {
    const message = errorMessage(err);
    await refreshDevices();
    setDeviceError(message);
  };

  const ownDevice = (device: DeviceInventoryEntry) =>
    props.selfDeviceId != null && device.id === props.selfDeviceId;

  const updateGrant = async (
    device: DeviceInventoryEntry,
    key: "input" | "tabs" | "app",
    value: boolean,
  ) => {
    setDeviceError(null);
    try {
      const grant: Grant_Deserialize = { ...device.grant, [key]: value };
      if (key === "app" && value) {
        grant.input = true;
        grant.tabs = true;
      } else if (key !== "app" && !value && device.grant.app) {
        grant.app = false;
      }
      await props.bridge.invoke("remote_device_update", {
        id: device.id,
        expectedEpoch: device.grantEpoch,
        grant,
      });
      await refreshDevices();
    } catch (err) {
      const message = errorMessage(err);
      // A concurrent change bumped the epoch; refetch before retrying.
      if (message.includes("stale_epoch")) {
        await refreshDevices();
        setDeviceError("Device changed, try again");
      } else {
        await reloadAfterError(message);
      }
    }
  };

  const setAction = async (
    device: DeviceInventoryEntry,
    spaceId: string,
    action: (typeof orchestrationActions)[number],
    checked: boolean,
  ) => {
    if (savingGrant()) return;
    setSavingGrant(true);
    try {
      await setOrchestrationGrant(device, spaceId, action, checked);
      await refreshDevices();
    } catch (err) {
      await reloadAfterError(err);
    } finally {
      setSavingGrant(false);
    }
  };

  const setSpaces = async (
    device: DeviceInventoryEntry,
    spaceId: string | null,
    checked: boolean,
  ) => {
    setDeviceError(null);
    const available = (props.spaces ?? []).map((space) => space.id);
    const current = device.restrictedSpaces === false ? available : device.spaceIds;
    const next =
      spaceId === null
        ? available
        : checked
          ? [...new Set([...current, spaceId])]
          : current.filter((id) => id !== spaceId);
    try {
      await remoteDeviceSetSpaces(
        device.id,
        device.grantEpoch,
        next,
        spaceId === null && checked,
      );
      await refreshDevices();
    } catch (err) {
      const message = errorMessage(err);
      // A concurrent assignment bumped the epoch; refetch before retrying.
      if (message.includes("stale_epoch")) {
        await refreshDevices();
        setDeviceError("Device changed, try again");
      } else {
        await reloadAfterError(message);
      }
    }
  };

  const revoke = async (id: string) => {
    setPendingRevoke(null);
    setDeviceError(null);
    try {
      await props.bridge.invoke("remote_device_revoke", { id });
      await refreshDevices();
    } catch (err) {
      await reloadAfterError(err);
    }
  };

  // Devices with one name stay apart by a number, in the order of the list.
  const label = (device: DeviceInventoryEntry) => {
    const name = device.name || device.id;
    const same = devices().filter(
      (other) => !ownDevice(other) && (other.name || other.id) === name,
    );
    const at = same.findIndex((other) => other.id === device.id);
    return at > 0 ? `${name} (${at + 1})` : name;
  };

  return (
    <SettingGroup
      title="Devices"
      class={props.class ?? "mt-3"}
      action={props.action}
      note={props.note}
    >
      {props.children}
      <Show when={deviceError()}>
        {(e) => (
          <p role="alert" class="px-3 py-2 text-[11px] text-destructive">
            {e()}
          </p>
        )}
      </Show>
      <Show
        when={devices().length > 0}
        fallback={
          <p class="px-3 py-2 text-[11px] text-muted-foreground">
            No paired devices.
          </p>
        }
      >
        <ul class="divide-y divide-border/60">
          <For each={devices()} keyed={(device) => device.id}>
            {(device) => {
              const name = () => label(device());
              const open = () => openDevice() === device().id;
              const confirmRevoke = (trigger?: HTMLElement) =>
                setPendingRevoke({ id: device().id, name: name(), trigger });
              return (
                <li>
                  <div class={ROW}>
                    <div class="flex min-w-0 flex-1 basis-40 flex-col gap-0.5">
                      <span class="text-xs font-medium break-words">
                        {ownDevice(device()) ? "This device" : name()}
                      </span>
                      <span class="text-[11px] text-muted-foreground">
                        {rights(device().grant)} · {seenAt(device().lastSeen)}
                      </span>
                    </div>
                    <Show when={!props.readOnly && !ownDevice(device())}>
                      <div class="flex items-center gap-2">
                        <RowActions
                          label={name()}
                          actions={[
                            {
                              label: open() ? "Close access" : "Access",
                              icon: Shield01Icon,
                              select: () =>
                                setOpenDevice(open() ? null : device().id),
                            },
                            {
                              label: "Revoke",
                              icon: Delete02Icon,
                              destructive: true,
                              select: () => confirmRevoke(),
                            },
                          ]}
                        >
                          <Button
                            type="button"
                            variant="outline"
                            aria-label={`Access for ${name()}`}
                            aria-expanded={open() ? "true" : "false"}
                            onClick={() =>
                              setOpenDevice(open() ? null : device().id)
                            }
                          >
                            Access
                          </Button>
                          <Button
                            type="button"
                            variant="destructive"
                            aria-label={`Revoke ${name()}`}
                            onClick={(event) =>
                              confirmRevoke(event.currentTarget)
                            }
                          >
                            Revoke
                          </Button>
                        </RowActions>
                      </div>
                    </Show>
                  </div>
                  <Show
                    when={open() && !props.readOnly && !ownDevice(device())}
                  >
                    <div class="flex flex-col gap-2 border-t border-border/60 bg-muted/30 px-3 py-2 text-xs">
                      <div class="flex flex-wrap gap-x-5">
                        <For each={GRANTS}>
                          {([key, text]) => (
                            <label class={CHECK}>
                              <input
                                type="checkbox"
                                checked={device().grant[key]}
                                aria-label={`${name()} ${text}`}
                                onChange={(e) =>
                                  void updateGrant(
                                    device(),
                                    key,
                                    e.currentTarget.checked,
                                  )
                                }
                              />
                              {text}
                            </label>
                          )}
                        </For>
                      </div>
                      <p class="text-[11px] text-muted-foreground">
                        {appControlHint}
                      </p>
                      <Show when={(props.spaces ?? []).length > 0}>
                        <div class="text-[11px] font-medium text-muted-foreground">
                          Spaces
                        </div>
                        <Show when={device().restrictedSpaces !== undefined}>
                          <label class={CHECK}>
                            <input
                              type="checkbox"
                              aria-label={`${name()} all current and future Spaces`}
                              checked={!device().restrictedSpaces}
                              disabled={devices().some(
                                (row) => ownDevice(row) && row.restrictedSpaces,
                              )}
                              onChange={(event) =>
                                void setSpaces(device(), null, event.currentTarget.checked)
                              }
                            />
                            All current and future Spaces
                          </label>
                        </Show>
                        <ul class="flex flex-col">
                          <For
                            each={props.spaces ?? []}
                            keyed={(space) => space.id}
                          >
                            {(space) => {
                              const assigned = () =>
                                device().restrictedSpaces === false ||
                                device().spaceIds.includes(space().id);
                              const permissions = () =>
                                grantTarget()?.device === device().id &&
                                grantTarget()?.space === space().id;
                              return (
                                <li>
                                  <div class="flex flex-wrap items-center justify-between gap-x-3">
                                    <label class={CHECK}>
                                      <input
                                        type="checkbox"
                                        checked={assigned()}
                                        aria-label={`${name()} space ${space().name}`}
                                        onChange={(e) =>
                                          void setSpaces(
                                            device(),
                                            space().id,
                                            e.currentTarget.checked,
                                          )
                                        }
                                      />
                                      <span class="min-w-0 break-words">
                                        {space().name}
                                      </span>
                                    </label>
                                    <Show
                                      when={device().grant.app && assigned()}
                                    >
                                      <Button
                                        type="button"
                                        variant="ghost"
                                        size="xs"
                                        class="text-muted-foreground"
                                        aria-label={`Orchestration permissions for ${name()} in ${space().name}`}
                                        aria-expanded={
                                          permissions() ? "true" : "false"
                                        }
                                        onClick={() =>
                                          setGrantTarget(
                                            permissions()
                                              ? null
                                              : {
                                                  device: device().id,
                                                  space: space().id,
                                                },
                                          )
                                        }
                                      >
                                        Orchestration permissions
                                      </Button>
                                    </Show>
                                  </div>
                                  <Show
                                    when={
                                      device().grant.app &&
                                      assigned() &&
                                      permissions()
                                    }
                                  >
                                    <fieldset
                                      class="mb-1 ml-5 grid grid-cols-2 gap-x-3"
                                      disabled={savingGrant()}
                                    >
                                      <For each={orchestrationActions}>
                                        {(action) => (
                                          <label
                                            class={CHECK}
                                            title={
                                              action === "cliDecisions"
                                                ? cliDecisionsHint
                                                : undefined
                                            }
                                          >
                                            <input
                                              type="checkbox"
                                              checked={
                                                device().orchestration?.[
                                                  space().id
                                                ]?.[action] === true
                                              }
                                              aria-label={`${name()} ${space().name} ${actionLabel(action)}`}
                                              onChange={(e) => {
                                                const checked =
                                                  e.currentTarget.checked;
                                                e.currentTarget.checked =
                                                  device().orchestration?.[
                                                    space().id
                                                  ]?.[action] === true;
                                                void setAction(
                                                  device(),
                                                  space().id,
                                                  action,
                                                  checked,
                                                );
                                              }}
                                            />
                                            {actionLabel(action)}
                                          </label>
                                        )}
                                      </For>
                                    </fieldset>
                                  </Show>
                                </li>
                              );
                            }}
                          </For>
                        </ul>
                      </Show>
                    </div>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
      <Show when={pendingRevoke()}>
        {(target) => (
          <Dialog
            title={`Revoke ${target().name}?`}
            description={`${target().name} will be disconnected immediately and must pair again to reconnect.`}
            class="break-words"
            showCloseButton={false}
            returnFocus={target().trigger}
            onDismiss={() => setPendingRevoke(null)}
          >
            <div class="flex justify-end gap-2">
              <Button
                variant="outline"
                data-dialog-initial-focus
                onClick={() => setPendingRevoke(null)}
              >
                Cancel
              </Button>
              <Button
                variant="destructive"
                onClick={() => void revoke(target().id)}
              >
                Revoke
              </Button>
            </div>
          </Dialog>
        )}
      </Show>
    </SettingGroup>
  );
}
