import {
  commands,
  type ManualUpdateInfo,
  type UpdaterSnapshot_Serialize,
} from "@/core/commands";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { writeClipboardText } from "@/core/textClipboard";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Progress } from "@/ui/progress";
import { toast } from "@/ui/toast";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  createMemo,
  createSignal,
  Match,
  onCleanup,
  Show,
  Switch,
} from "solid-js";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function UpdaterNotice() {
  const topic = useTopic("updater") as { value?: UpdaterSnapshot_Serialize };
  const status = createMemo(() => {
    const status = topic.value?.status;
    switch (status?.kind) {
      case "available":
      case "manual-available":
      case "downloading":
      case "ready":
        return status;
    }
  });
  const [submitting, setSubmitting] = createSignal(false);
  const canDismiss = () => {
    const kind = status()?.kind;
    return (
      !submitting() && (kind === "available" || kind === "manual-available")
    );
  };
  const dismiss = () => {
    if (canDismiss()) void commands.updaterDismiss().catch(console.error);
  };
  const install = () => {
    if (submitting() || status()?.kind !== "available") return;
    setSubmitting(true);
    void commands
      .updaterDownloadAndInstall()
      .catch(console.error)
      .finally(() => setSubmitting(false));
  };
  const title = () => {
    const update = status();
    switch (update?.kind) {
      case "available":
        return `Tyller v${update.update.version} is available`;
      case "manual-available":
        return `Tyller v${update.info.version} is available`;
      case "downloading":
        return "Downloading update…";
      case "ready":
        return "Installing update…";
      default:
        return "";
    }
  };
  const available = () => {
    const update = status();
    return update?.kind === "available" ? update.update : undefined;
  };
  const manual = () => {
    const update = status();
    return update?.kind === "manual-available" ? update.info : undefined;
  };
  const download = () => {
    const update = status();
    return update?.kind === "downloading" ? update : undefined;
  };

  return (
    <Show when={status()}>
      <Dialog
        wide
        title={title()}
        onDismiss={dismiss}
        showCloseButton={canDismiss()}
      >
        <Switch>
          <Match when={available()}>
            {(update) => (
              <>
                <p class="text-xs text-muted-foreground">
                  {update().body || "A new version is ready to install."}
                </p>
                {/* The host refuses an install asked for by a browser. */}
                <Show when={isRemoteWorkspace()}>
                  <p class="text-xs text-muted-foreground">
                    Install it from the Tyller window on the computer that runs
                    it.
                  </p>
                </Show>
                <div class="flex justify-end gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={dismiss}
                    disabled={submitting()}
                  >
                    Later
                  </Button>
                  <Show when={!isRemoteWorkspace()}>
                    <Button
                      type="button"
                      size="sm"
                      onClick={install}
                      disabled={submitting()}
                    >
                      Install &amp; restart
                    </Button>
                  </Show>
                </div>
              </>
            )}
          </Match>
          <Match when={manual()}>
            {(info) => <ManualUpdate info={info()} onDismiss={dismiss} />}
          </Match>
          <Match when={download()}>
            {(progress) => (
              <DownloadProgress
                downloaded={progress().downloaded ?? 0}
                total={progress().contentLength}
              />
            )}
          </Match>
          <Match when={status()?.kind === "ready"}>
            <p aria-live="polite" class="text-xs text-muted-foreground">
              Tyller will restart automatically after installation.
            </p>
          </Match>
        </Switch>
      </Dialog>
    </Show>
  );
}

function DownloadProgress(props: { downloaded: number; total: number | null }) {
  const percent = () =>
    props.total ? Math.min(100, (props.downloaded / props.total) * 100) : null;
  return (
    <>
      <p class="text-xs text-muted-foreground">
        {percent() == null
          ? formatBytes(props.downloaded)
          : `${percent()?.toFixed(0)}% — ${formatBytes(props.downloaded)}`}
      </p>
      <Progress
        aria-label="Download progress"
        value={percent()}
        class={percent() == null ? "mt-2 animate-pulse" : "mt-2"}
      />
    </>
  );
}

function ManualUpdate(props: {
  info: ManualUpdateInfo;
  onDismiss: () => void;
}) {
  const [copied, setCopied] = createSignal(false);
  const command = () => props.info.command;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let active = true;
  onCleanup(() => {
    clearTimeout(timeout);
    active = false;
  });
  const copy = async () => {
    try {
      const text = command();
      if (!text) return;
      await writeClipboardText(text);
      if (!active || command() !== text) return;
      clearTimeout(timeout);
      setCopied(true);
      timeout = setTimeout(() => setCopied(false), 1500);
    } catch (error) {
      toast.error("Couldn't copy", { description: String(error) });
    }
  };

  return (
    <>
      <p class="text-xs text-muted-foreground">
        You're on v{props.info.currentVersion}.{" "}
        {command()
          ? "Run this command to update."
          : "This copy does not update itself: get the new one from the release page."}
      </p>
      <Show when={command()}>
        <div class="mt-2 flex items-center gap-2 rounded-md border border-border/60 bg-muted/40 px-3 py-2 font-mono text-[12px]">
          <span class="flex-1 select-all">$ {command()}</span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => void copy()}
          >
            {copied() ? "Copied" : "Copy"}
          </Button>
        </div>
      </Show>
      <div class="flex justify-end gap-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => props.onDismiss()}
        >
          Later
        </Button>
        <Button
          type="button"
          size="sm"
          onClick={() =>
            void openUrl(props.info.releaseUrl).catch(console.error)
          }
        >
          Open release page
        </Button>
      </div>
    </>
  );
}
