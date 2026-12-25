import { createSignal } from "solid-js";
import { commands, type WorkspaceEnv } from "@/core/commands";
import { dyPrefs } from "@/core/dyPrefs";

/** A folder Tyller serves at `http://localhost:<port>/` (modules/live_server). */
export type LiveServerInfo = {
  id: number;
  /** The served folder, canonical, in its workspace's spelling. */
  root: string;
  port: number;
  url: string;
  /** Addresses for other devices, when shared on the local network. */
  lanUrls: string[];
  /** Changes made outside Tyller reload the page too (a folder on this machine). */
  watching: boolean;
};

export type LiveServer = LiveServerInfo & { workspace: WorkspaceEnv };

function workspaceScopeKey(env: WorkspaceEnv): string {
  switch (env.kind) {
    case "wsl":
      return `wsl:${env.distro}`;
    case "ssh":
      return `ssh:${env.host}`;
    case "local":
      return "local";
  }
}

function sameWorkspaceEnv(a: WorkspaceEnv, b: WorkspaceEnv): boolean {
  return workspaceScopeKey(a) === workspaceScopeKey(b);
}

const [serversSignal, setServersSignal] = createSignal<readonly LiveServer[]>([]);

async function start(
  path: string,
  opts: { lan?: boolean; workspace?: WorkspaceEnv } = {},
): Promise<LiveServer> {
  const workspace = opts.workspace ?? ({ kind: "local" } as WorkspaceEnv);
  const info = await commands.liveServerStart(
    path,
    workspace,
    opts.lan ?? false,
    dyPrefs().liveServerBasePort,
  );
  const server: LiveServer = { ...info, workspace };
  setServersSignal((current) => [
    ...current.filter(
      (other) =>
        other.id !== server.id &&
        !(other.root === server.root && sameWorkspaceEnv(other.workspace, workspace)),
    ),
    server,
  ]);
  return server;
}

async function stop(id: number): Promise<void> {
  await commands.liveServerStop(id);
  setServersSignal((current) => current.filter((server) => server.id !== id));
}

export const useLiveServerStore = {
  servers: serversSignal,
  getState: () => ({
    servers: serversSignal(),
    start,
    stop,
  }),
  setState: (partial: { servers?: readonly LiveServer[] }) => {
    setServersSignal(partial.servers ?? []);
  },
};

/** Files a live server can open directly; other files serve their folder. */
export function isLiveServerPage(path: string): boolean {
  return /\.html?$/i.test(path);
}

/**
 * The address of `path` on `server`: the file itself when it is inside the
 * served folder, otherwise the folder's own address.
 */
export function liveServerUrl(server: LiveServerInfo, path: string): string {
  const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
  const root = norm(server.root);
  const target = norm(path);
  const windows = /^[a-z]:\//i.test(root);
  const inside = windows
    ? target.toLowerCase().startsWith(`${root.toLowerCase()}/`)
    : target.startsWith(`${root}/`);
  if (!inside || !isLiveServerPage(target)) return server.url;
  const rel = target.slice(root.length + 1);
  return server.url + rel.split("/").map(encodeURIComponent).join("/");
}

/** The served folder's name, for labels. */
export function liveServerName(server: LiveServerInfo): string {
  return (
    server.root
      .replace(/[\\/]+$/, "")
      .split(/[\\/]/)
      .pop() || server.root
  );
}
