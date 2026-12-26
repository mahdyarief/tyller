import {
  commands,
  type LspActivation,
  type LspCustomServer,
} from "@/core/commands";
import { allServers, type LspPreset } from "@/core/lspPresets";
import { writeClipboardText } from "@/core/textClipboard";
import { resolveLspSwitchState } from "@/features/settings/components/lspSwitchState";
import { Button } from "@/ui/button";
import { Dialog } from "@/ui/dialog";
import { Icon } from "@/ui/Icon";
import { Input } from "@/ui/input";
import { Switch } from "@/ui/switch";
import {
  Copy01Icon,
  Delete02Icon,
  Refresh01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  Show,
} from "solid-js";
import {
  DIALOG_ACTIONS,
  describeError,
  Field,
  SettingGroup,
  SettingRow,
  SettingsError,
  useSettings,
} from "../SettingsForm";
import { RowActions } from "../RowActions";

const [detected, setDetected] = createSignal<
  ReadonlyMap<string, string | null>
>(new Map());
const pending = new Map<string, Promise<string | null>>();

function detect(command: string, again = false): Promise<string | null> {
  if (!again) {
    const request = pending.get(command);
    if (request) return request;
    const current = detected().get(command);
    if (current !== undefined) return Promise.resolve(current);
  } else {
    setDetected((previous) => {
      const values = new Map(previous);
      values.delete(command);
      return values;
    });
  }
  const next = commands
    .lspDetect(command)
    .catch(() => null)
    .then((path) => {
      if (pending.get(command) === next) {
        pending.delete(command);
        setDetected((previous) => new Map(previous).set(command, path));
      }
      return path;
    });
  pending.set(command, next);
  return next;
}

export function LspServersGroup() {
  const settings = useSettings();
  const custom = () => settings.prefs.lspCustomServers;
  const servers = createMemo(() => allServers(custom()));
  const [installTarget, setInstallTarget] = createSignal<LspPreset>();
  const [adding, setAdding] = createSignal(false);
  createEffect(servers, (list) => {
    for (const server of list) void detect(server.command);
  });

  const activate = (id: string, value: LspActivation) =>
    commands.settingsSetLspActivation(id, value);
  const remove = async (id: string) => {
    const lspActivation = { ...settings.prefs.lspActivation };
    delete lspActivation[id];
    await settings.update(
      {
        lspActivation,
        lspCustomServers: custom().filter((server) => server.id !== id),
      },
      undefined,
      null,
    );
  };

  return (
    <>
      <SettingGroup
        title="Language servers"
        action={
          <Button
            type="button"
            variant="outline"
            onClick={() => setAdding(true)}
          >
            Add custom server
          </Button>
        }
      >
        <For each={servers()}>
          {(server) => {
            const { id } = server;
            const path = () => detected().get(server.command);
            const state = () =>
              resolveLspSwitchState(
                settings.prefs.lspActivation[id] === "enabled",
                path(),
              );
            const status = () =>
              path() ?? (path() === null ? "not found on PATH" : "checking...");
            return (
              <SettingRow
                label={
                  <span class="flex items-center gap-1.5">
                    {server.name}
                    <Show when={path()}>
                      <span class="size-1.5 rounded-full bg-emerald-500" />
                    </Show>
                  </span>
                }
                description={`${server.command} (${Object.keys(server.languages).join(", ")}) - ${status()}`}
              >
                <div class="flex items-center gap-2">
                  <RowActions
                    label={server.name}
                    actions={[
                      {
                        label: "Detect again",
                        icon: Refresh01Icon,
                        select: () => void detect(server.command, true),
                      },
                      ...(custom().some((item) => item.id === id)
                        ? [
                            {
                              label: "Remove server",
                              icon: Delete02Icon,
                              destructive: true,
                              select: () => settings.submit(() => remove(id)),
                            },
                          ]
                        : []),
                    ]}
                  >
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      class="text-muted-foreground"
                      aria-label={`Detect ${server.name} again`}
                      title="Detect again"
                      onClick={() => void detect(server.command, true)}
                    >
                      <Icon icon={Refresh01Icon} size={14} strokeWidth={1.75} />
                    </Button>
                    <Show when={custom().some((item) => item.id === id)}>
                      <Button
                        type="button"
                        variant="destructive"
                        size="icon"
                        aria-label={`Remove ${server.name} server`}
                        title="Remove server"
                        onClick={() => settings.submit(() => remove(id))}
                      >
                        <Icon
                          icon={Delete02Icon}
                          size={14}
                          strokeWidth={1.75}
                        />
                      </Button>
                    </Show>
                  </RowActions>
                  <Switch
                    checked={state().checked}
                    disabled={state().checking}
                    aria-label={`${state().checked ? "Disable" : "Enable"} ${server.name} language server`}
                    onCheckedChange={(checked) => {
                      if (!checked)
                        settings.submit(() => activate(id, "dismissed"));
                      else if (state().enableAction === "enable") {
                        settings.submit(() => activate(id, "enabled"));
                      } else if (state().enableAction === "install") {
                        setInstallTarget(server);
                      }
                    }}
                  />
                </div>
              </SettingRow>
            );
          }}
        </For>
      </SettingGroup>
      <AddCustomServerDialog open={adding()} onClose={() => setAdding(false)} />
      <Show when={installTarget()} keyed>
        {(server) => (
          <InstallDialog
            server={server}
            onClose={() => setInstallTarget(undefined)}
            detect={() => detect(server.command, true)}
            enable={() => activate(server.id, "enabled")}
          />
        )}
      </Show>
    </>
  );
}

const fields = [
  ["name", "Name", "Zig"],
  ["command", "Command", "zls"],
  ["args", "Arguments", "--stdio"],
  ["extensions", "File extensions", "zig, zon"],
  ["languageId", "LSP language id", "zig"],
  ["rootMarkers", "Root markers", "build.zig"],
] as const;

function AddCustomServerDialog(props: { open: boolean; onClose: () => void }) {
  const settings = useSettings();
  const emptyDraft = {
    name: "",
    command: "",
    args: "",
    extensions: "",
    languageId: "",
    rootMarkers: "",
  };
  const [draft, setDraft] = createSignal(emptyDraft);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal("");
  const commaList = (value: string) =>
    value
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean);
  const extensions = createMemo(() =>
    commaList(draft().extensions)
      .map((ext) => ext.replace(/^\./, "").toLowerCase())
      .filter(Boolean),
  );
  const valid = () =>
    !!(draft().name.trim() && draft().command.trim() && extensions().length);
  const save = async () => {
    if (!valid() || saving()) return;
    const value = draft();
    const command = value.command.trim();
    const id = `custom-${command}`;
    const language = value.languageId.trim() || extensions()[0];
    const server: LspCustomServer = {
      id,
      name: value.name.trim(),
      command,
      args: value.args.trim() ? value.args.trim().split(/\s+/) : [],
      languages: Object.fromEntries(extensions().map((ext) => [ext, language])),
      rootMarkers: commaList(value.rootMarkers),
    };
    setError("");
    setSaving(true);
    try {
      await settings.update(
        {
          lspCustomServers: [
            ...settings.prefs.lspCustomServers.filter((item) => item.id !== id),
            server,
          ],
          lspActivation: { ...settings.prefs.lspActivation, [id]: "enabled" },
        },
        undefined,
        null,
      );
      setDraft(emptyDraft);
      props.onClose();
    } catch (error) {
      setError(describeError(error));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Show when={props.open}>
      <Dialog title="Custom language server" onDismiss={props.onClose}>
        <form
          class="flex flex-col gap-4"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <div class="flex flex-col gap-2.5">
            <For each={fields}>
              {([field, label, placeholder]) => (
                <Field label={label}>
                  <Input
                    type="text"
                    value={draft()[field]}
                    onInput={(event) => {
                      const value = event.currentTarget.value;
                      setDraft((previous) => ({ ...previous, [field]: value }));
                    }}
                    placeholder={placeholder}
                  />
                </Field>
              )}
            </For>
          </div>
          <SettingsError message={error()} />
          <div class={DIALOG_ACTIONS}>
            <Button type="submit" size="sm" disabled={!valid() || saving()}>
              Add server
            </Button>
          </div>
        </form>
      </Dialog>
    </Show>
  );
}

function InstallDialog(props: {
  server: LspPreset;
  onClose: () => void;
  detect: () => Promise<string | null>;
  enable: () => Promise<unknown>;
}) {
  const [error, setError] = createSignal("");
  const [copied, setCopied] = createSignal(false);
  const [checking, setChecking] = createSignal(false);
  const [notFound, setNotFound] = createSignal(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let active = true;
  onCleanup(() => {
    active = false;
    clearTimeout(copyTimer);
  });

  const run = async (action: () => Promise<unknown>) => {
    setError("");
    try {
      await action();
    } catch (error) {
      if (active) setError(describeError(error));
    }
  };
  const copy = async (command: string) => {
    await writeClipboardText(command);
    if (!active) return;
    setCopied(true);
    clearTimeout(copyTimer);
    copyTimer = setTimeout(() => setCopied(false), 1500);
  };
  const checkAgain = async () => {
    setChecking(true);
    setNotFound(false);
    try {
      const path = await props.detect();
      if (!active) return;
      if (path) {
        await props.enable();
        if (active) props.onClose();
      } else {
        setNotFound(true);
      }
    } finally {
      if (active) setChecking(false);
    }
  };

  return (
    <Dialog
      title={`Install ${props.server.name} language server`}
      onDismiss={props.onClose}
      description={
        <>
          Tyller could not find{" "}
          <code class="font-mono text-foreground">{props.server.command}</code>{" "}
          on your PATH. Install it, then check again to enable this language
          server.
        </>
      }
    >
      <Show
        when={props.server.install}
        keyed
        fallback={
          <p class="rounded-lg border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
            Install this custom server manually and make sure its command is
            available on PATH.
          </p>
        }
      >
        {(install) => (
          <div class="flex items-center gap-2 rounded-lg border border-border bg-muted/40 px-3 py-2 font-mono text-[11px]">
            <span class="min-w-0 flex-1 select-text break-all">
              {install.command}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              class="text-muted-foreground"
              title="Copy install command"
              aria-label="Copy install command"
              onClick={() => void run(() => copy(install.command))}
            >
              <Icon
                icon={copied() ? Tick02Icon : Copy01Icon}
                size={14}
                strokeWidth={1.75}
              />
            </Button>
          </div>
        )}
      </Show>
      <Show when={notFound()}>
        <p class="text-[11px] text-destructive">
          Still not found. Finish the installation and make sure the command is
          available on PATH.
        </p>
      </Show>
      <SettingsError message={error()} />
      <div class="flex items-center justify-end gap-2">
        <Show when={props.server.install} keyed>
          {(install) => (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              class="mr-auto"
              onClick={() => void run(() => openUrl(install.docsUrl))}
            >
              Documentation
            </Button>
          )}
        </Show>
        <Button
          type="button"
          size="sm"
          disabled={checking()}
          onClick={() => void run(checkAgain)}
        >
          <Icon
            icon={Refresh01Icon}
            size={12}
            strokeWidth={1.9}
            class={checking() ? "animate-spin" : undefined}
          />
          {checking() ? "Checking..." : "Check again"}
        </Button>
      </div>
    </Dialog>
  );
}
