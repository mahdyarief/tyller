import type { GithubRepo } from "@/core/commands";
import { createSignal } from "solid-js";

export type PullSelection = {
  folder: string;
  repo: GithubRepo;
  number: number;
};

declare global {
  interface WindowEventMap {
    "tyller:open-github-item": CustomEvent<PullSelection>;
  }
}

export const [reviewPull, selectReviewPull] = createSignal<PullSelection>();

export function requestPullReview(selection: PullSelection) {
  window.dispatchEvent(
    new CustomEvent("tyller:open-github-item", { detail: selection }),
  );
}
