import type { GithubRepo } from "@/core/commands";

export type ItemRef = { repo: GithubRepo; number: number };

export const nameOf = ({ host, owner, name }: GithubRepo) =>
  `${host}/${owner}/${name}`;
