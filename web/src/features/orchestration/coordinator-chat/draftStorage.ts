import { defaultStorage } from "@/core/defaultStorage";
import { remoteContextKey, remoteDraftOwner } from "@/core/remoteWorkspace";
import { createSignal } from "solid-js";
import type { Scope } from "./attachments/transfer";
import { pendingDraft, recover, type Submission } from "./draftReceipt";

export function taskDraft(about: string, createdAt?: number) {
  return createdAt === undefined ? about : `${about}@${createdAt}`;
}

type Version = { request?: string; uncertain?: boolean; pending?: boolean };
function storage(remote: boolean) {
  // Capture the tab owner once. Never adopt an unowned legacy web draft.
  const owner = remote && remoteDraftOwner();
  const prefix = owner
    ? `tyller.coordinator.draft:${owner}:`
    : "tyller.coordinator.draft:";
  function key({ spaceId, activationEpoch }: Scope, about?: string) {
    const parts = [spaceId, activationEpoch];
    if (about) parts.push(about);
    return prefix + JSON.stringify(parts);
  }
  // Keep the existing plain-text storage format. Two edits, even back to
  // identical words, have different identities in this document.
  const versions = new Map<string, Version>();
  const fallback = new Map<string, string>();
  const [answers, setAnswers] = createSignal(new Set<string>());
  const keys = new Set<string>();
  let indexed = false;
  function store() {
    return remote ? window.sessionStorage : defaultStorage();
  }
  function read(name: string) {
    if (fallback.has(name)) return fallback.get(name) ?? "";
    try {
      return store()?.getItem(name) ?? "";
    } catch {
      return "";
    }
  }
  function track(name: string, present: boolean) {
    if (!name.includes(',"answer/') || keys.has(name) === present) return;
    if (present) keys.add(name);
    else keys.delete(name);
    setAnswers(new Set(keys));
  }
  function write(name: string, text: string, version: Version = {}) {
    if (text) versions.set(name, version);
    else versions.delete(name);
    try {
      const target = store();
      if (!target) throw Error();
      if (text) target.setItem(name, text);
      else target.removeItem(name);
      fallback.delete(name);
    } catch {
      // Never let quota or a blocked Storage getter break the editor.
      // Do not leave an ordinary, resendable copy behind on quota failure.
      try {
        store()?.removeItem(name);
      } catch {
        /* Storage is unavailable. */
      }
      fallback.set(name, text);
    }
    track(name, !!text);
    return version;
  }
  function slot(scope: Scope, about?: string) {
    const scoped = key(scope, about);
    // Existing drafts predate the optional task creation stamp.
    const legacy = about?.replace(/@\d+$/, "");
    let name = scoped;
    if (legacy !== about && !read(scoped) && read(key(scope, legacy)))
      name = key(scope, legacy);
    const context = remoteContextKey();
    let saved = read(name);
    const comment = !!about?.startsWith("comment/");
    let recovery = recover(scoped, saved, comment);
    // An older key may now hold a pending send for a different task instance.
    if (name !== scoped && recovery.foreign) {
      name = scoped;
      saved = "";
      recovery = { text: "" };
    }
    const initial = recovery.text;
    const known = versions.get(name);
    const pending = !!(recovery.incomplete || recovery.retry);
    const same =
      known &&
      !!known.pending === pending &&
      (!pending || known.request === recovery.retry?.request);
    let version: Version = same
      ? known
      : {
          request: recovery.retry?.request,
          uncertain: pending,
          pending,
        };
    if (saved) versions.set(name, version);
    let words = initial;
    const inContext = () => context === remoteContextKey();
    const current = () =>
      inContext() && versions.get(name) === version && saved === read(name);
    return {
      initial,
      recovery,
      inContext,
      current,
      submitted(message: Submission) {
        const imageOnly = message.images?.length && !saved && !read(name);
        if (!current() && !(imageOnly && inContext())) return;
        version.request = message.request;
        version.pending = true;
        saved = pendingDraft(scoped, words, message, comment);
        write(name, saved, version);
      },
      refused() {
        if (!current()) return;
        version.pending = false;
        saved = words;
        write(name, saved, version);
      },
      version: () => version,
      save(text: string) {
        if (!inContext()) return;
        words = text;
        saved = text;
        version = write(name, text);
      },
      remove() {
        if (current()) write(name, "");
      },
    };
  }
  function earlier(
    scope: Scope,
    task: number,
    createdAt?: number,
    active?: number,
    parts?: Set<string>,
  ) {
    if (!indexed) {
      try {
        const target = store();
        for (let i = 0; target && i < target.length; i++) {
          const name = target.key(i);
          if (name?.startsWith(prefix) && name.includes(',"answer/'))
            keys.add(name);
        }
        indexed = true;
      } catch {
        /* In-memory drafts still work. */
      }
    }
    answers();
    const start = key(scope, `answer/${task}/`).slice(0, -2);
    const revisions = new Set<number>();
    for (const name of keys) {
      if (!name.startsWith(start)) continue;
      const [revision, stamp] = name.slice(start.length, -2).split("@");
      if (stamp && Number(stamp) !== createdAt) continue;
      if (parts && /^\d+\/[a-zA-Z0-9_-]{1,32}$/.test(revision) && read(name)) {
        parts.add(revision);
        continue;
      }
      const rev = Number(revision);
      if (Number.isSafeInteger(rev) && rev !== active && read(name))
        revisions.add(rev);
    }
    return [...revisions];
  }
  return { slot, earlier };
}
const desktop = storage(false);
let browser: ReturnType<typeof storage> | undefined;
let pairing = "";
export function drafts(remote: boolean) {
  if (!remote) return desktop;
  if (!browser || pairing !== remoteContextKey()) {
    pairing = remoteContextKey();
    browser = storage(true);
  }
  return browser;
}
