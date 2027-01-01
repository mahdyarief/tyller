import type { GithubRepo } from "@/core/commands";

export type TaskLink = {
  kind: "commit" | "pull";
  /** A short hash, or `#12`. */
  label: string;
  /** Only with a known repository. */
  url?: string;
  repo?: GithubRepo;
  number?: number;
};

const ADDRESS = /^https:\/\/([^/]+)\/([^/]+)\/([^/]+)\/(commit|pull)\/([0-9a-f]+)$/;

const link = (kind: TaskLink["kind"], id: string, repo?: GithubRepo): TaskLink => ({
  kind,
  label: kind === "pull" ? `#${id}` : id.slice(0, 7),
  url: repo && `https://${repo.host}/${repo.owner}/${repo.name}/${kind}/${id}`,
  repo,
  number: kind === "pull" ? Number(id) : undefined,
});

/** `here` is the repository of the Space, for a link that names none. */
export function readLink(text: string, here?: GithubRepo): TaskLink {
  const [, host, owner, name, kind, id] = ADDRESS.exec(text) ?? [];
  if (id) return link(kind as TaskLink["kind"], id, { host, owner, name });
  return text.startsWith("#") ? link("pull", text.slice(1), here) : link("commit", text, here);
}

/** What a closed card in Tasks keeps. Its commits are in the open one. */
export const pullLinks = (links: readonly string[] = []) =>
  links.filter((text) => readLink(text).kind === "pull");

/** The few links a closed row has room for: pull requests first, then the newest commits. */
export function mainLinks(links: readonly string[], room = 3) {
  const isPull = (text: string) => readLink(text).kind === "pull";
  const newest = [...links].reverse();
  const kept = new Set(
    [...newest.filter(isPull), ...newest.filter((text) => !isPull(text))].slice(0, room),
  );
  return links.filter((text) => kept.has(text));
}
