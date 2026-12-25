import { createSignal, Show } from "solid-js";
import { pairDevice, RemoteError, type Device } from "./api";

export type PairingOutcome = "paired" | "failed";
export type PairingMessage = { kind: PairingOutcome; text: string };

const CODE_LENGTH = 6;
// Matches CODE_ALPHABET in src-tauri/src/modules/web_remote/devices.rs:
// A-Z and digits 2-9, without I, O, 0 or 1 (the characters people confuse).
const CODE_ALPHABET = new Set("ABCDEFGHJKLMNPQRSTUVWXYZ23456789");

/**
 * Keeps only pairing-alphabet characters, uppercases them, and cap at 6.
 * Mixed alphanumeric codes survive intact; confusable characters the
 * server never issues (I, O, 0, 1) and any separators are dropped.
 */
export function normalizePairingCode(raw: string): string {
  return raw
    .toUpperCase()
    .split("")
    .filter((ch) => CODE_ALPHABET.has(ch))
    .slice(0, CODE_LENGTH)
    .join("");
}

export function isCompletePairingCode(raw: string): boolean {
  return normalizePairingCode(raw).length === CODE_LENGTH;
}

function defaultDeviceName(): string {
  const ua = navigator.userAgent;
  if (/Android/.test(ua)) return "Android phone";
  if (/iPhone|iPad/.test(ua)) return "iPhone";
  if (/Mac/.test(ua)) return "Mac";
  if (/Windows/.test(ua)) return "Windows PC";
  if (/Linux/.test(ua)) return "Linux PC";
  return "Browser";
}

function messagesFor(status: number, text: string): PairingMessage {
  if (status === 401) {
    return {
      kind: "failed",
      text: text || "That code has expired. Start remote access again and use the new code.",
    };
  }
  if (status === 429) {
    return {
      kind: "failed",
      text: text || "Too many tries. Wait a moment, then use a fresh code.",
    };
  }
  if (status === 400) {
    return {
      kind: "failed",
      text: text || "The code is not valid. Check it and try again.",
    };
  }
  return { kind: "failed", text: text || `Could not pair (${status}). Try again.` };
}

/**
 * The unpaired browser's whole world. Ported from React PairingScreen.
 * Codes are single-use: every failed submit fetches a fresh one. A device
 * name is remembered only for the next keystroke of convenience.
 */
export function PairingScreen(props: {
  onPaired: (device: Device) => void;
}) {
  const [code, setCode] = createSignal("");
  const [deviceName, setDeviceName] = createSignal(defaultDeviceName());
  const [busy, setBusy] = createSignal(false);
  const [message, setMessage] = createSignal<PairingMessage | null>(null);
  const [notice, setNotice] = createSignal<string | null>(null);

  const submit = async (event: Event) => {
    event.preventDefault();
    const codeValue = normalizePairingCode(code());
    if (codeValue.length !== CODE_LENGTH || busy()) return;
    setBusy(true);
    setMessage(null);
    try {
      const device = await pairDevice(codeValue, deviceName().trim() || defaultDeviceName());
      props.onPaired(device);
    } catch (error) {
      if (error instanceof RemoteError) {
        setMessage(messagesFor(error.status, error.message));
      } else {
        setMessage({
          kind: "failed",
          text: error instanceof Error ? error.message : String(error),
        });
      }
      // One code, one use: clear so the next submit uses a fresh code.
      setCode("");
      setNotice("Codes are single-use. Paste the new code from Tyller.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <main class="mx-auto flex min-h-dvh w-full max-w-sm flex-col items-center justify-center gap-4 p-4">
      <h1 class="text-[15px] font-semibold tracking-tight">Connect to Tyller</h1>
      <p class="text-center text-xs text-muted-foreground">
        In Tyller, open Settings → Remote, turn on remote access, and copy the
        pairing code it shows. It expires after a few minutes and works once.
      </p>
      <form onSubmit={(event) => void submit(event)} class="flex w-full flex-col gap-3">
        <label class="flex flex-col gap-1 text-xs text-muted-foreground">
          Pairing code
          <input
            value={code()}
            onInput={(event) => {
              event.currentTarget.value = normalizePairingCode(event.currentTarget.value);
              setCode(event.currentTarget.value);
            }}
            inputmode="text"
            autocomplete="one-time-code"
            maxlength={CODE_LENGTH}
            placeholder="ABC234"
            aria-invalid={message()?.kind === "failed" ? "true" : undefined}
            class="h-7 rounded-md border border-border bg-background px-2.5 font-mono text-base tracking-widest outline-none focus:border-primary"
          />
        </label>
        <label class="flex flex-col gap-1 text-xs text-muted-foreground">
          This device's name
          <input
            value={deviceName()}
            onInput={(event) => { setDeviceName(event.currentTarget.value); }}
            class="h-7 rounded-md border border-border bg-background px-2.5 text-xs outline-none focus:border-primary"
          />
        </label>
        <Show when={message()}>
          {(m) => (
            <p role="status" class="text-xs text-destructive">
              {m().text}
            </p>
          )}
        </Show>
        <Show when={notice()}>
          <p role="status" class="text-xs text-muted-foreground">
            {notice()}
          </p>
        </Show>
        <button
          type="submit"
          disabled={busy() || !isCompletePairingCode(code())}
          class="hit-area relative h-7 self-center rounded-md bg-primary px-2.5 text-xs font-medium text-primary-foreground disabled:opacity-50"
        >
          {busy() ? "Connecting…" : "Connect"}
        </button>
      </form>
    </main>
  );
}
