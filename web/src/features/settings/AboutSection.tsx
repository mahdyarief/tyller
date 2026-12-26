import { commands, type UpdaterSnapshot_Serialize } from "@/core/commands";
import { isRemoteWorkspace } from "@/core/remoteWorkspace";
import { useTopic } from "@/core/state";
import { Button } from "@/ui/button";
import { Icon } from "@/ui/Icon";
import { GithubIcon, Globe02Icon } from "@hugeicons/core-free-icons";
import { getName, getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import { arch, platform } from "@tauri-apps/plugin-os";
import { createSignal, type Element, onSettled, Show } from "solid-js";
import { version as pageVersion } from "../../../../package.json";
import { CARD, ROW, SectionHeader, SettingGroup, useSettings } from "./SettingsForm";

const REPO_URL = "https://github.com/mahdyarief/tyller";
const WEBSITE = "https://github.com/mahdyarief/tyller";

const PLATFORM_LABEL: Record<string, string> = {
  macos: "macOS",
  windows: "Windows",
  linux: "Linux",
  ios: "iOS",
  android: "Android",
  freebsd: "FreeBSD",
};

export function AboutSection() {
  // The host refuses these calls from a browser, but it serves a page built
  // with it, so the page knows the version.
  const browser = isRemoteWorkspace();
  const [version, setVersion] = createSignal(browser ? pageVersion : "");
  const [name, setName] = createSignal("Tyller");
  const [build, setBuild] = createSignal("");
  const topic = useTopic("updater") as { value?: UpdaterSnapshot_Serialize };
  const form = useSettings();
  const status = () => topic.value?.status;
  const checkLabel = () => {
    const update = status();
    switch (update?.kind) {
      case "uptodate":
        return "You're up to date";
      case "error":
        return "Check failed — retry";
      case "checking":
        return "Checking…";
      case "downloading":
        return "Downloading…";
      case "ready":
        return "Restart to install";
      case "available":
        // The host refuses an install asked for by a browser.
        return browser
          ? `v${update.update.version} is available`
          : `Install v${update.update.version}`;
      case "manual-available":
        return `Update to v${update.info.version}`;
      default:
        return "Check for updates";
    }
  };
  const errorMessage = () => {
    const update = status();
    return update?.kind === "error" ? update.message : undefined;
  };
  const progress = () => {
    const update = status();
    if (update?.kind === "downloading" && update.contentLength)
      return `${Math.min(100, Math.round(((update.downloaded ?? 0) / update.contentLength) * 100))}%`;
  };
  const onUpdateClick = () =>
    form.submit(() => {
      const update = status();
      if (update?.kind === "available")
        return commands.updaterDownloadAndInstall();
      if (update?.kind === "manual-available")
        return openUrl(update.info.releaseUrl);
      return commands.updaterCheckNow();
    });
  onSettled(() => {
    if (browser) return;
    form.submit(async () => {
      const [version, name] = await Promise.all([getVersion(), getName()]);
      setVersion(version);
      setName(name);
      try {
        const os = platform();
        setBuild(`${PLATFORM_LABEL[os] ?? os} · ${arch()}`);
      } catch {
        setBuild("");
      }
    });
  });
  const link = (url: string, icon: typeof GithubIcon, label: string) => (
    <Button
      type="button"
      variant="link"
      class="px-0 text-foreground"
      onClick={() => form.submit(() => openUrl(url))}
    >
      <Icon icon={icon} size={12} strokeWidth={1.75} />
      {label}
    </Button>
  );
  const detail = (name: string, value: Element) => (
    <div class={ROW}>
      <dt class="text-xs font-medium">{name}</dt>
      <dd class="text-xs">{value}</dd>
    </div>
  );
  return (
    <div class="flex flex-col gap-5">
      <SectionHeader title="About" description="Version, license and links." />

      <SettingGroup>
        <div class={ROW}>
          <div class="flex min-w-0 items-center gap-3">
            <img src="/logo.png" alt="" class="size-9" draggable={false} />
            <div class="flex min-w-0 flex-col">
              <span class="text-xs font-medium">
                {name()} <span class="font-mono">v{version() || "—"}</span>
              </span>
              <span class="text-[11px] text-muted-foreground">
                Open-source terminal emulator
              </span>
            </div>
          </div>
          <Show when={!browser || status()}>
            <Button
              onClick={onUpdateClick}
              disabled={
                !status() ||
                (browser && status()?.kind === "available") ||
                ["checking", "downloading", "ready"].includes(
                  status()?.kind ?? "",
                )
              }
            >
              {checkLabel()}
            </Button>
          </Show>
        </div>
        <Show when={errorMessage()}>
          <p class="px-3 py-2 font-mono text-[11px] break-all text-destructive">
            {errorMessage()}
          </p>
        </Show>
        <Show when={progress()}>
          <p class="px-3 py-2 text-[11px] text-muted-foreground">
            {progress()}
          </p>
        </Show>
      </SettingGroup>

      <SettingGroup
        title="Details"
        plain
        action={
          <div class="flex items-center gap-2">
            <Button
              variant="outline"
              onClick={() => form.submit(() => openUrl(REPO_URL))}
            >
              <Icon icon={GithubIcon} size={12} strokeWidth={1.75} />
              View on GitHub
            </Button>
            <Button
              variant="outline"
              onClick={() =>
                form.submit(() => openUrl(`${REPO_URL}/issues/new`))
              }
            >
              Report an issue
            </Button>
          </div>
        }
      >
        <dl class={CARD}>
          {detail(
            "Build",
            <span class="font-mono">
              {build() ? `${build()} · v${version()}` : `v${version()}`}
            </span>,
          )}
          {detail("Bundle ID", <span class="font-mono">io.github.mahdyarief.tyller</span>)}
          {detail("License", "Apache 2.0")}
          {detail("Source code", link(REPO_URL, GithubIcon, "mahdyarief/tyller"))}
          {detail("Website", link(WEBSITE, Globe02Icon, "github.com/mahdyarief/tyller"))}
        </dl>
      </SettingGroup>
    </div>
  );
}
