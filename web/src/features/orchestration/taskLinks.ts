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
