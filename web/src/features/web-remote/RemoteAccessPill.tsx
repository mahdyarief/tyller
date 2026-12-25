import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { Wifi01Icon, WifiOff01Icon } from "@hugeicons/core-free-icons";
import { createSignal, onCleanup, Show } from "solid-js";
import { errorMessage } from "@/core/errorMessage";
import { writeClipboardText } from "@/core/textClipboard";
import type { PairingInfo, RemoteBind } from "@/core/bindings";
import { DeviceList } from "./DeviceList";
import { readRemoteOptions } from "./lastOptions";

/** Wire shape of remote_access_status / _start (see lastOptions). */
export type RemoteAccessInfo = {
  running: boolean;
  viewers: number;
  https?: boolean;
  urls: string[];
};

/** Everything the pill needs from the desktop shell. All calls go through
 *  the injected `invoke`; this module imports no Tauri API directly, so the
 *  public monitor graph stays free of native APIs. */
export type RemoteAccessBridge = {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  listen(onInfo: (info: RemoteAccessInfo) => void): Promise<() => void>;
  openSettings(): void;
};


/**
 * Header pill for remote access. Ported from React RemoteAccessPill.
 */
export function RemoteAccessPill(props: {
  bridge: RemoteAccessBridge;
  bind?: RemoteBind;
  port?: number;
  allowPlainLan?: boolean;
  https?: boolean;
  /** Native workspace spaces, for per-device assignment. */
  spaces?: readonly { id: string; name: string }[];
}) {
  const [info, setInfo] = createSignal<RemoteAccessInfo | null>(null);
  const [open, setOpen] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [pairing, setPairing] = createSignal<{ info: PairingInfo; at: number } | null>(null);
  const copyUrl = async (url: string) => {
    setError(null);
    try { await writeClipboardText(url); } catch (e) { setError(`Couldn't copy: ${errorMessage(e)}`); }
  };

  const refresh = async () => {
    try {
      const next = await props.bridge.invoke<RemoteAccessInfo>("remote_access_status");
      setInfo(next);
    } catch { /* poll again later */ }
  };

  let unlisten: (() => void) | null = null;
  let timer: ReturnType<typeof setInterval> | undefined;
  void (async () => {
    await refresh();
    try {
      unlisten = await props.bridge.listen((next) => {
        setInfo(next);
      });
    } catch { /* poll covers it */ }
    timer = setInterval(() => void refresh(), 10000);
  })();
  onCleanup(() => {
    unlisten?.();
    if (timer) clearInterval(timer);
  });

  const togglePopover = () => {
    setOpen(!open());
  };

  const startOptions = () => {
    const saved = readRemoteOptions();
    return {
      bind: props.bind ?? saved.bind,
      port: props.port ?? saved.port,
      allowPlainLan: props.allowPlainLan ?? saved.allowPlainLan,
      https: props.https ?? saved.https,
    };
  };

  const startPairing = async () => {
    setError(null);
    try {
      const pair = await props.bridge.invoke<PairingInfo>("remote_pairing_start");
      setPairing({ info: pair, at: Date.now() });
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  const toggle = async () => {
    const current = info();
    if (!current) return;
    setError(null);
    try {
      if (current.running) { await props.bridge.invoke("remote_access_stop"); setInfo((prev) => (prev ? { ...prev, running: false, viewers: 0 } : prev)); }
      else { await props.bridge.invoke("remote_access_start", startOptions()); await refresh(); }
    } catch (err) { setError(errorMessage(err)); }
  };

  const running = () => info()?.running ?? false;

  return (
    <div class="relative">
      <button
        type="button"
        aria-expanded={open() ? "true" : "false"}
        aria-label={running() ? "Remote access on" : "Remote access off"}
        onClick={togglePopover}
        class={`flex h-6 shrink-0 items-center gap-1 rounded-md px-2 text-[11px] font-medium ${
          running()
            ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-400"
            : "text-muted-foreground hover:bg-accent"
        }`}
      >
        <Icon icon={running() ? Wifi01Icon : WifiOff01Icon} size={12} strokeWidth={2} />
        Remote
        {running() && (info()?.viewers ?? 0) > 0 ? ` · ${info()?.viewers}` : ""}
      </button>
      <Show when={open()}>
        <div role="dialog" aria-label="Remote access" class="absolute right-0 bottom-full z-50 mb-2 max-h-[70vh] w-80 max-w-[calc(100vw-16px)] overflow-y-auto rounded-lg border border-border bg-card p-3 shadow-md">
          <div class="flex items-center justify-between gap-2">
            <span class="text-xs font-medium">Remote access</span>
            <input
              type="checkbox"
              role="switch"
              checked={running()}
              aria-checked={running() ? "true" : "false"}
              aria-label="Toggle remote access"
              onChange={() => void toggle()}
            />
          </div>
          <Show when={error()}>
            <p role="alert" class="mt-2 text-xs text-destructive">{error()}</p>
          </Show>
          <Show when={running()} fallback={<p class="mt-2 text-xs text-muted-foreground">Off. Turn it on to pair a phone or browser ({startOptions().bind}).</p>}>
            <div class="mt-2 flex flex-col gap-2">
              <p class="text-xs text-muted-foreground">
                {info()?.https ? "HTTPS on." : "Tip: HTTPS lets the browser show notifications."} {startOptions().bind}.
              </p>
              <ul class="flex flex-col gap-1">
                {(info()?.urls ?? []).map((url) => (
                  <li class="flex items-center gap-2">
                    <code class="min-w-0 flex-1 truncate text-xs">{url}</code>
                    <Button type="button" variant="outline" aria-label={`Copy ${url}`} onClick={() => void copyUrl(url)}>
                      Copy
                    </Button>
                  </li>
                ))}
              </ul>
              <Button
                type="button"
                variant="outline"
                onClick={() => void startPairing()}
                class="self-start"
              >
                Pair a device
              </Button>
              <Show when={pairing()}>
                {(p) => (
                  <div class="rounded-md border border-border/60 bg-muted/30 p-2 text-xs">
                    <div>Code: <code class="font-medium">{p().info.code}</code></div>
                    <div class="mt-1 break-all text-muted-foreground">{p().info.url}</div>
                    <div class="mt-1 text-muted-foreground">Expires in {pairing()!.info.expiresInSec}s</div>
                  </div>
                )}
              </Show>
            </div>
          </Show>

          <DeviceList
            bridge={props.bridge}
            spaces={props.spaces}
            refreshOn={() => info()}
          />

          <button
            type="button"
            onClick={() => {
              setOpen(false);
              props.bridge.openSettings();
            }}
            class="mt-3 text-xs text-muted-foreground underline hover:text-foreground"
          >
            Open Settings → Remote
          </button>
        </div>
      </Show>
    </div>
  );
}
