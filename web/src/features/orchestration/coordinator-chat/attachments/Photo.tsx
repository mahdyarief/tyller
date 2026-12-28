import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/icon";
import { Cancel01Icon, RefreshIcon } from "@hugeicons/core-free-icons";
import { createEffect, createSignal, For, Show } from "solid-js";
import type { ImageDraft } from "./draft";
import { marker, parts } from "./markers";
import { readImage, type Scope } from "./transfer";

function Photo(props: {
  index: number;
  blob?: Blob;
  sent?: {
    scope: Scope;
    turn: string;
    id: string;
    openers: Map<string, () => void>;
  };
}) {
  let tile!: HTMLSpanElement;
  const [url, setUrl] = createSignal("");
  const [open, setOpen] = createSignal(false);
  const [missing, setMissing] = createSignal(false);
  createEffect(
    () => props.blob ?? props.sent,
    (source) => {
      let live = true;
      let src = "";
      let observer: IntersectionObserver | undefined;
      function show(blob: Blob) {
        if (live) {
          src = URL.createObjectURL(blob);
          setUrl(src);
        }
      }
      if (source instanceof Blob) show(source);
      else if (source) {
        let started = false;
        const load = () => {
          if (started) return;
          started = true;
          observer?.disconnect();
          void readImage(source.scope, source.turn, source.id)
            .then(show)
            .catch(() => {
              if (live) setMissing(true);
            });
        };
        source.openers.set(source.id, () => {
          load();
          setOpen(true);
        });
        if (typeof IntersectionObserver === "undefined") load();
        else {
          observer = new IntersectionObserver(
            (entries) => {
              if (entries.some((e) => e.isIntersecting)) load();
            },
            { rootMargin: "80px" },
          );
          observer.observe(tile);
        }
      }
      return () => {
        live = false;
        observer?.disconnect();
        if (src) URL.revokeObjectURL(src);
      };
    },
  );
  const label = () => `Image ${props.index + 1}`;
  return (
    <span ref={tile} class="chat-photo">
      <span aria-hidden="true">#{props.index + 1}</span>
      <Show when={!missing()} fallback="Image unavailable">
        <Show when={url()} fallback="…">
          <Button
            variant="ghost"
            class="size-full p-0"
            aria-label={`Open image ${props.index + 1}`}
            onClick={() => setOpen(true)}
          >
            <img
              src={url()}
              alt={label()}
              class="size-full rounded-sm object-cover"
              onError={() => setMissing(true)}
            />
          </Button>
          <Show when={open()}>
            <Dialog
              wide
              title={label()}
              showCloseButton
              onDismiss={() => setOpen(false)}
            >
              <img
                src={url()}
                alt={label()}
                class="mx-auto max-h-[75dvh] max-w-full object-contain"
              />
            </Dialog>
          </Show>
        </Show>
      </Show>
    </span>
  );
}

export function SentImages(props: {
  scope: Scope;
  turn: string;
  ids: string[];
  text?: string;
}) {
  const openers = new Map<string, () => void>();
  return (
    <>
      {parts(props.text ?? "", props.ids.length).map((part) =>
        typeof part === "number" ? (
          <Button
            variant="ghost"
            class="image-reference"
            onClick={() => openers.get(props.ids[part - 1])?.()}
          >
            {marker(part)}
          </Button>
        ) : (
          part
        ),
      )}
      <span class="mt-1 flex flex-wrap gap-2">
        <For each={props.ids} keyed={(id) => id}>
          {(id, index) => (
            <Photo
              index={index()}
              sent={{ scope: props.scope, turn: props.turn, id: id(), openers }}
            />
          )}
        </For>
      </span>
    </>
  );
}

export function ImageStrip(props: {
  draft: ImageDraft;
  generation: number;
  disabled: boolean;
  support?: string | null;
}) {
  const d = props.draft;
  return (
    <Show when={d.items().length > 0 || d.error()}>
      <div class="order-first col-span-full min-w-0 px-1.5 pt-1">
        <div class="flex gap-2 overflow-x-auto py-0.5 empty:hidden">
          <For each={d.items()} keyed={(item) => item.key}>
            {(item, index) => (
              <div class="relative flex shrink-0 items-center gap-1">
                <Photo index={index()} blob={item().blob} />
                <Show when={!item().id && !item().failed}>
                  <span
                    role="status"
                    class="pointer-events-none absolute bottom-0 left-0 rounded bg-black/80 px-1 text-xs text-white"
                  >
                    Uploading
                  </span>
                </Show>
                <Show when={item().failed}>
                  <Button
                    variant="secondary"
                    size="icon"
                    class="pointer-coarse:size-11"
                    aria-label={`Retry image ${index() + 1}`}
                    disabled={props.disabled}
                    onClick={() => d.resume(item(), props.generation)}
                  >
                    <Icon icon={RefreshIcon} aria-hidden="true" />
                  </Button>
                </Show>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  class={`pointer-coarse:size-11 ${item().failed ? "" : "pointer-fine:absolute pointer-fine:top-0 pointer-fine:right-0 pointer-fine:bg-black/75 pointer-fine:text-white pointer-fine:hover:bg-black/90 pointer-fine:hover:text-white"}`}
                  aria-label={`Remove image ${index() + 1}`}
                  disabled={props.disabled}
                  onClick={() => d.remove(item().key)}
                >
                  <Icon icon={Cancel01Icon} aria-hidden="true" />
                </Button>
              </div>
            )}
          </For>
        </div>
        <Show when={d.error()}>
          <p role="alert" class="text-amber-800 dark:text-amber-400">
            {d.error()}
          </p>
        </Show>
        <Show when={d.items().length > 0 && props.support !== "supported"}>
          <p
            role="status"
            class={
              props.support === "unknown"
                ? "text-koma-dim"
                : "text-amber-800 dark:text-amber-400"
            }
          >
            {props.support === "unknown"
              ? "This model may not read images."
              : "This model can't read images. Switch models or remove the images."}
          </p>
        </Show>
      </div>
    </Show>
  );
}
