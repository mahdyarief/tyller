import { writeClipboardText } from "@/core/textClipboard";
import { Icon } from "@/ui/Icon";
import { CloudIcon } from "@hugeicons/core-free-icons";
import { createSignal, Show } from "solid-js";

export type SshStatus = { host: string; state: "connected" | "connecting" | "disconnected" | "error"; error?: string | null };
function sanitize(error: string | null | undefined): string | null {
  if (!error) return null;
  // Strip anything that looks like a credential/token assignment or key path.
  return error.replace(/(password|token|secret|api[-_]?key)\s*[:=]\s*\S+/gi, "$1: [redacted]").replace(/(\/|\\)[^\s]*(\.pem|id_rsa|id_ed25519)[^\s]*/g, "[key]");
}
/** Status portion of row 189: SSH state in footer, copyable sanitized error. */
export function SshStatusPill(props: { status?: SshStatus | null; onError?(e: unknown): void }) {
  const [open, setOpen] = createSignal(false);
  const err = () => sanitize(props.status?.error);
  const copy = () => {
    const text = err();
    if (!text) return;
    void writeClipboardText(text).catch((e) => props.onError?.(e));
  };
  return (
    <Show when={props.status}>
      {(s) => (
        <div class="relative">
          <button
            type="button" aria-label={`SSH ${s().host}: ${s().state}`} aria-expanded={open() ? "true" : "false"}
            title={err() ?? `SSH ${s().host}: ${s().state}`}
            onClick={() => setOpen((v) => !v)}
            class="flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            <Icon icon={CloudIcon} size={12} />
            <span class="max-w-24 truncate">{s().host}</span>
            <span class={s().state === "error" || s().state === "disconnected" ? "text-destructive" : ""}>{s().state}</span>
          </button>
          <Show when={open()}>
            <div role="dialog" aria-label="SSH status" class="absolute bottom-full right-0 z-40 mb-1 w-72 rounded-lg border border-border bg-popover p-3 text-[11px] shadow-md">
              <div>{s().host} — {s().state}</div>
              <Show when={err()} fallback={<div class="text-muted-foreground">No error.</div>}>
                {(e) => (
                  <>
                    <pre class="mt-1 whitespace-pre-wrap break-words text-destructive">{e()}</pre>
                    <button type="button" class="mt-1 underline" onClick={copy}>Copy error</button>
                  </>
                )}
              </Show>
            </div>
          </Show>
        </div>
      )}
    </Show>
  );
}
