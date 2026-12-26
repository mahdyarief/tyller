export type AuditEntry = {
  timestampMs: number;
  deviceId: string;
  deviceName: string;
  cmd: string;
  class: string;
};

const labels = new Map([
  ["workspace_command", "Workspace action"],
  ["workspace_set_space_view", "Changed Space view"],
  ["workspace_pane", "Pane action"],
  ["workspace_leave_page", "Left workspace"],
  ["pty_write", "Sent terminal input"],
  ["pty_resize", "Resized terminal"],
  ["pty_view", "Viewed terminal"],
  ["pty_open", "Opened terminal"],
  ["pty_close", "Closed terminal"],
  ["settings_update", "Updated settings"],
  ["remote_device_forget", "Removed device"],
  ["remote_device_update", "Changed device access"],
  ["remote_device_set_spaces", "Changed Space access"],
]);

export function commandLabel(cmd: string) {
  return labels.get(cmd) ?? cmd;
}

const BURST_GAP_MS = 5000;

export function groupActivity(entries: AuditEntry[]) {
  const groups: (AuditEntry & { count: number })[] = [];
  let previous: AuditEntry | undefined;
  for (const entry of entries) {
    const group = groups.at(-1);
    if (
      group &&
      previous &&
      entry.cmd === group.cmd &&
      entry.deviceId === group.deviceId &&
      entry.class === group.class &&
      Math.abs(previous.timestampMs - entry.timestampMs) <= BURST_GAP_MS
    ) {
      group.count++;
    } else {
      if (groups.length === 50) break;
      groups.push({ ...entry, count: 1 });
    }
    previous = entry;
  }
  return groups;
}
