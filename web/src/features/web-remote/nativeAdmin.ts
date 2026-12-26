import { invoke } from "@tauri-apps/api/core";

export const orchestrationActions = [
  "view",
  "manage",
  "approve",
  "cliDecisions",
  "takeover",
  "assign",
  "stop",
  "usageRead",
  "usageQuota",
] as const;
export type OrchestrationGrant = Record<(typeof orchestrationActions)[number], boolean>;

export type DeviceInventoryEntry = {
  id: string;
  name: string;
  lastSeen: number;
  grant: { input: boolean; tabs: boolean; app: boolean };
  grantEpoch: number;
  spaceIds: string[];
  restrictedSpaces?: boolean;
  /** Effective permissions per Space, automatic ones included; absent means none. */
  orchestration?: Record<string, OrchestrationGrant>;
};

export type Assignment = { id: string; grantEpoch: number; spaceIds: string[] };

/** The only place that names the owner-only raw commands (§4.2). */
export const remoteDevicesInventory = () =>
  invoke<DeviceInventoryEntry[]>("remote_devices_inventory");

export const remoteDeviceSetSpaces = (
  id: string,
  expectedEpoch: number,
  spaceIds: string[],
  allSpaces = false,
) =>
  invoke<Assignment>("remote_device_set_spaces", {
    id,
    expectedEpoch,
    spaceIds,
    ...(allSpaces && { allSpaces }),
  });

/** Raw, native-only folder picker (§9.1); not in bindings.ts. */
export const workspacePickFolder = (defaultPath: string | null) =>
  invoke<string | null>("workspace_pick_folder", { defaultPath });

export const setOrchestrationGrant = (
  device: DeviceInventoryEntry,
  spaceId: string,
  action: keyof OrchestrationGrant,
  checked: boolean,
) => {
  const current = device.orchestration?.[spaceId];
  const grant = Object.fromEntries(orchestrationActions.map((key) => [
    key, key === action ? checked : current?.[key] === true,
  ]));
  return invoke<void>("remote_device_set_orchestration", {
    id: device.id, expectedEpoch: device.grantEpoch, spaceId, grant,
  });
};
