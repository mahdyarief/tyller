// Other Tyller hosts this browser can switch to, kept on this device only
// (localStorage, per origin). Each host is its own install and its own
// pairing; the list just saves typing the address.

const KEY = "tyller.otherHosts";
export const MAX_OTHER_HOSTS = 10;

export type OtherHost = { origin: string; label?: string };

type HostStorage = Pick<Storage, "getItem" | "setItem">;

function defaultStorage(): HostStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** An `https://` origin with nothing after it, or null. */
export function normalizeHostOrigin(input: string): string | null {
  let url: URL;
  try {
    url = new URL(input.trim());
  } catch {
    return null;
  }
  if (url.protocol !== "https:" || url.username || url.password) return null;
  if (url.pathname !== "/" || url.search || url.hash) return null;
  return url.origin;
}

export function addOtherHost(
  hosts: OtherHost[],
  input: string,
  label: string,
  selfOrigin: string,
): { ok: true; hosts: OtherHost[] } | { ok: false; error: string } {
  const origin = normalizeHostOrigin(input);
  if (!origin)
    return {
      ok: false,
      error: "Give an https:// address, like https://name.tailnet.ts.net",
    };
  if (origin === selfOrigin) return { ok: false, error: "That is this host." };
  if (hosts.some((h) => h.origin === origin))
    return { ok: false, error: "That host is already listed." };
  if (hosts.length >= MAX_OTHER_HOSTS)
    return { ok: false, error: `At most ${MAX_OTHER_HOSTS} hosts.` };
  const name = label.trim();
  return {
    ok: true,
    hosts: [...hosts, name ? { origin, label: name } : { origin }],
  };
}

export function removeOtherHost(
  hosts: OtherHost[],
  origin: string,
): OtherHost[] {
  return hosts.filter((h) => h.origin !== origin);
}

export function readOtherHosts(storage = defaultStorage()): OtherHost[] {
  let raw: unknown;
  try {
    raw = JSON.parse(storage?.getItem(KEY) ?? "[]");
  } catch {
    return [];
  }
  if (!Array.isArray(raw)) return [];
  const hosts: OtherHost[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const { origin, label } = item as Record<string, unknown>;
    const clean =
      typeof origin === "string" ? normalizeHostOrigin(origin) : null;
    if (!clean || hosts.some((h) => h.origin === clean)) continue;
    hosts.push(
      typeof label === "string" && label
        ? { origin: clean, label }
        : { origin: clean },
    );
    if (hosts.length === MAX_OTHER_HOSTS) break;
  }
  return hosts;
}

export function writeOtherHosts(
  hosts: OtherHost[],
  storage = defaultStorage(),
): void {
  try {
    storage?.setItem(KEY, JSON.stringify(hosts));
  } catch {
    // A full or blocked storage only loses the list.
  }
}

/**
 * Opens another host's app. shortcut: on Android Chrome a page cannot launch
 * another origin's installed app; this opens a tab (or a Custom Tab inside an
 * installed app) whose menu offers "Open in app". Revisit if Chrome's link
 * capturing for installed apps ships.
 */
export function openOtherHost(origin: string): void {
  const url = `${origin}/app/`;
  // Not the "noopener" feature: with it window.open always returns null.
  const opened = window.open(url, "_blank");
  if (opened) opened.opener = null;
  else window.location.assign(url);
}
