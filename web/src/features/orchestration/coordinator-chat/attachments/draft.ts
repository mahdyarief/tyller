import type { ChatAction } from "@/core/bindings";
import { errorMessage } from "@/core/errorMessage";
import {
  remoteContextKey,
  subscribeRemoteContext,
} from "@/core/remoteWorkspace";
import { createSignal, untrack } from "solid-js";
import { composerDraft, privateInput } from "../draft";
import { insert, without } from "./markers";
import { nativeImage, type Scope, upload } from "./transfer";

type Send = Extract<ChatAction, { kind: "sendMessage" }>;
export type Attachment = {
  key: number;
  blob?: Blob;
  id?: string;
  failed?: boolean;
};
type Source = File | string | undefined;
const retained = new Map<string, ReturnType<typeof create>>();
const formats = /^image\/(png|jpeg|webp)$/i;
const extension = /\.(png|jpe?g|webp)$/i;
const invalid = "Only PNG, JPEG and WebP images can be attached.";
const total = "Images must total 6 MiB or less.";

function create(scope: Scope, remote: boolean, key: string, about?: string) {
  const text = composerDraft(
    scope.spaceId,
    scope.activationEpoch,
    remote,
    () => entries.length,
    about ??
      (scope.chatId && scope.chatId !== "base"
        ? `chat/${scope.chatId}`
        : undefined),
  );
  let field: HTMLTextAreaElement | undefined;
  let edit = text.edit;
  function mark(first: number, last = first) {
    if (!field || last < first) return;
    insert(field, first, last);
    edit(field.value);
  }
  function unmark(key: number, shift: boolean) {
    const index = entries.findIndex((i) => i.key === key);
    if (index < 0) return;
    const value = field?.value ?? text.draft();
    const next = without(value, entries.length, index + 1, shift);
    if (next !== value) edit(next);
  }
  // Multiple files can be reserved before Solid publishes the next render.
  let entries: Attachment[] = [];
  const [items, publish] = createSignal(entries);
  function replace(next: Attachment[]) {
    if (next.length !== entries.length) text.forgetRequest();
    entries = next;
    publish(next);
  }
  const [error, setError] = createSignal("");
  const stored = !about ? text.recovery : undefined;
  const [retry, setRetry] = createSignal<Send | undefined>(
    stored?.retry && { kind: "sendMessage", ...stored.retry },
  );
  const [incomplete, setIncomplete] = createSignal(!!stored?.incomplete);
  const [sending, setSending] = createSignal(false);
  let serial = 0;
  let tail = Promise.resolve();
  let expires: ReturnType<typeof setTimeout> | undefined;
  let mounts = 0;
  let detach: (() => void) | undefined;

  let expired = false;
  let pending = false;
  let uncertain = false;
  function keep() {
    clearTimeout(expires);
    const sendingText =
      !about && (pending || uncertain) && untrack(text.canRetain);
    if (expired || (!entries.length && !sendingText)) {
      detach?.();
      detach = undefined;
      if (retained.get(key) === model) retained.delete(key);
    } else {
      retained.set(key, model);
      if (remote) detach ??= subscribeRemoteContext(expire);
      if (!mounts) expires = setTimeout(expire, 86400000);
    }
  }
  function expire() {
    expired = true;
    clear();
  }
  function clear() {
    replace([]);
    setError("");
    uncertain = false;
    setIncomplete(false);
    setRetry(undefined);
    keep();
  }
  function remove(key: number) {
    unmark(key, true);
    replace(entries.filter((i) => i.key !== key));
    setError("");
    keep();
  }
  const current = (key: number) => entries.find((i) => i.key === key);
  function update(key: number, patch: Partial<Attachment>) {
    replace(entries.map((i) => (i.key === key ? { ...i, ...patch } : i)));
  }
  function enqueue(
    key: number,
    generation: number,
    source?: Source,
    blob?: Blob,
  ) {
    tail = tail.then(async () => {
      if (!current(key)) return;
      if (!blob) {
        try {
          const file =
            source instanceof Blob ? source : await nativeImage(source);
          if (!file || !current(key)) {
            remove(key);
            return;
          }
          blob = await (await import("./encode")).encode(file);
        } catch (e) {
          if (!current(key)) return;
          remove(key);
          setError(
            e instanceof Error && e.message === "large"
              ? "Image is too large."
              : "Could not read this image.",
          );
          return;
        }
        if (!current(key)) return;
        if (
          entries.reduce((n, i) => n + (i.blob?.size ?? 0), blob.size) >
          6 * 1024 * 1024
        ) {
          remove(key);
          setError(total);
          return;
        }
        update(key, { blob });
      }
      try {
        const id = await upload(scope, generation, blob);
        if (current(key)) update(key, { id });
      } catch (e) {
        if (!current(key)) return;
        unmark(key, false);
        update(key, { failed: true });
        setError(
          errorMessage(e).includes("200 MiB")
            ? "Chat images reached the 200 MiB limit."
            : "Image upload failed.",
        );
      }
    });
  }

  function add(files: Source[], generation: number, drop = false) {
    setError("");
    const first = entries.length + 1;
    for (const source of files) {
      if (source === undefined || typeof source === "string") {
        if (remote) continue;
        if (source !== undefined && !extension.test(source)) {
          setError(invalid);
          continue;
        }
      } else if (!formats.test(source.type)) {
        setError(
          drop ? "Only images can be dropped from this computer." : invalid,
        );
        continue;
      }
      if (entries.length >= 4) {
        setError("Attach up to 4 images.");
        break;
      }
      const key = ++serial;
      replace([...entries, { key }]);
      keep();
      enqueue(key, generation, source);
    }
    mark(first, entries.length);
  }
  const model = {
    ...text,
    bind(input: HTMLTextAreaElement, change: (value: string) => void) {
      field = input;
      edit = change;
      return () => {
        field = undefined;
        edit = text.edit;
      };
    },
    retry,
    reviewing: () => !!retry() || incomplete(),
    stale(generation?: number, choice?: number | null) {
      const action = retry();
      return (
        incomplete() ||
        (!!action &&
          (action.generation !== generation ||
            (action.choiceRevision ?? undefined) !== (choice ?? undefined)))
      );
    },
    setRetry(action: Send) {
      uncertain = !privateInput.test(action.text);
      setRetry(action);
      keep();
    },
    sending,
    setSending(value: boolean) {
      pending = value;
      setSending(value);
      keep();
    },
    items,
    add,
    remove,
    error,
    clear,
    resume(item: Attachment, generation: number) {
      if (!item.failed || !item.blob) return;
      setError("");
      update(item.key, { failed: false });
      mark(entries.findIndex((i) => i.key === item.key) + 1);
      enqueue(item.key, generation, undefined, item.blob);
    },
    mount() {
      mounts++;
      clearTimeout(expires);
      return () => {
        mounts--;
        keep();
      };
    },
  };
  return model;
}

export type ImageDraft = ReturnType<typeof create>;
/** `about` keeps the words on one task apart from the chat's own draft. */
export function messageDraft(scope: Scope, remote: boolean, about?: string) {
  const key = JSON.stringify([
    scope.spaceId,
    scope.activationEpoch,
    about ? undefined : (scope.chatId ?? "base"),
    remote,
    remote ? remoteContextKey() : "",
    about,
  ]);
  return retained.get(key) ?? create(scope, remote, key, about);
}
