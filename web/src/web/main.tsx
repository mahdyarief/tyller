import { render } from "@solidjs/web";
import "./web.css";
import { createEffect, createSignal, lazy, Loading, Show } from "solid-js";
import { fetchDevice, type Device } from "./api";
import { PairingScreen } from "./PairingScreen";

const RemoteApp = lazy(() => import("./RemoteApp"));

type Phase = "loading" | "pair" | "monitor" | "error";

function BootLoading() {
  return (
    <div id="boot-loading" role="status" aria-live="polite" aria-label="Loading Tyller">
      <span class="tyller-mark" aria-hidden="true" />
      <span class="tyller-track" aria-hidden="true" />
      <span class="boot-label">Loading Tyller…</span>
    </div>
  );
}

function Root() {
  const [phase, setPhase] = createSignal<Phase>("loading");
  const [device, setDevice] = createSignal<Device | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  const boot = async () => {
    setPhase("loading");
    setError(null);
    try {
      const me = await fetchDevice();
      if (me) {
        setDevice(me);
        setPhase("monitor");
      } else {
        setPhase("pair");
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setPhase("error");
    }
  };

  void boot();

  // A confirmed 401 from the tab feed returns to pairing; an
  // authenticated denial (403/empty scope) stays in the monitor's
  // stable denied state instead of reloading in a loop.
  createEffect(() => [phase(), device()] as const, ([p, d]) => {
    if (p === "monitor" && !d) setPhase("pair");
  });

  const handleUnauthorized = () => {
    setDevice(null);
    setPhase("pair");
  };

  return (
    <Show
      when={phase() === "monitor" && device()}
      fallback={
        <Show
          when={phase() === "pair"}
          fallback={
            <Show
              when={phase() === "error"}
              fallback={<BootLoading />}
            >
              <main class="mx-auto flex min-h-dvh w-full max-w-sm flex-col items-center justify-center gap-3 p-4">
                <p role="alert" class="text-xs text-destructive">{error()}</p>
                <button type="button" onClick={() => void boot()} class="h-7 rounded-md bg-primary px-2.5 text-xs font-medium text-primary-foreground">
                  Retry
                </button>
                <p class="text-xs text-muted-foreground">Disconnect and try again: reload the page.</p>
              </main>
            </Show>
          }
        >
          <PairingScreen
            onPaired={(next) => {
              setDevice(next);
              setPhase("monitor");
            }}
          />
        </Show>
      }
    >
      <Loading fallback={<BootLoading />}>
        <RemoteApp
          device={device()!}
          onUnauthorized={handleUnauthorized}
          onDeviceRefresh={(next) => setDevice(next)}
        />
      </Loading>
    </Show>
  );
}

const root = document.getElementById("root");
if (root) {
  root.replaceChildren();
  render(() => <Root />, root);
}
