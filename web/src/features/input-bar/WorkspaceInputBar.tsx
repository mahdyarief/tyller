import { commands, type PaneNode, type Tab } from "@/core/commands";
import { homeRelativePath } from "@/core/homeRelativePath";
import { IS_LINUX, IS_MAC, IS_WINDOWS } from "@/core/platform";
import { Icon } from "@/ui/icon";
import {
  CommandLineIcon,
  Folder01Icon,
  GitBranchIcon,
} from "@hugeicons/core-free-icons";
import type { JSX } from "@solidjs/web";
import {
  type Component,
  createEffect,
  createSignal,
  Show,
} from "solid-js";
import { OsIcon } from "./OsIcon";

const OS = IS_MAC
  ? "macOS"
  : IS_WINDOWS
    ? "Windows"
    : IS_LINUX
      ? "Linux"
      : null;

function leafCwd(node: PaneNode, leafId: number): string | null | undefined {
  if (node.kind === "leaf") return node.id === leafId ? node.cwd : undefined;
  for (const child of node.children) {
    const cwd = leafCwd(child, leafId);
    if (cwd != null) return cwd;
  }
}

export function activeTerminalCwd(tab: Tab | undefined): string | null {
  return tab?.kind === "terminal"
    ? (leafCwd(tab.tree, tab.activeLeafId) ?? tab.cwd ?? null)
    : null;
}

function Chip(props: {
  label?: string;
  title?: string;
  icon?: typeof Folder01Icon;
  children?: JSX.Element;
}) {
  return (
    <div
      title={props.title}
      class={[
        "group inline-flex h-[22px] items-center gap-1.5 rounded-md border text-[11px] leading-none",
        props.label ? "px-2" : "px-1.5",
        "animate-in fade-in-0 zoom-in-95 duration-150 pointer-events-none select-none border-border/40 bg-foreground/[0.03] text-foreground/75",
      ]}
    >
      {props.children}
      <Show when={props.icon}>
        {(icon) => (
          <Icon
            icon={icon()}
            size={11}
            strokeWidth={1.75}
            class="shrink-0 text-foreground/60"
          />
        )}
      </Show>
      <Show when={props.label}>
        <span class="max-w-[12rem] truncate font-medium">{props.label}</span>
      </Show>
    </div>
  );
}

export function WorkspaceInputBar(props: {
  native: boolean;
  prompt?: Component<{
    leafId: number;
    focused: boolean;
    cwd?: string | null;
  }>;
  leafId?: number;
  ptyId?: number;
  block: boolean;
  terminal: boolean;
  cwd: string | null;
  home: string | null;
  branch?: string | null;
}) {
  const shellPrompt = () =>
    props.block && props.prompt && props.leafId !== undefined
      ? { Shell: props.prompt, leaf: props.leafId }
      : undefined;
  const [shell, setShell] = createSignal<string>();
  createEffect(
    () =>
      props.block && props.terminal && props.native
        ? { leaf: props.leafId, pty: props.ptyId }
        : null,
    (target) => {
      setShell(undefined);
      if (!target || (target.leaf !== undefined && target.pty === undefined))
        return;
      let current = true;
      const request =
        target.pty !== undefined
          ? commands.ptySessionShell(target.pty)
          : commands.ptyShellName();
      void request
        .then((value) => {
          if (current)
            setShell(value?.split(/[\\/]/).pop()?.replace(/\.exe$/i, "") || undefined);
        })
        .catch(() => {});
      return () => {
        current = false;
      };
    },
  );

  return (
    <Show when={props.block}>
      <div data-input-bar="" data-state="open" class="tyller-reveal">
        <div>
          <div class="shrink-0 border-t border-border/60 bg-foreground/[0.02] px-3 py-2">
            <div class="flex flex-col gap-2 rounded-lg px-1 py-1">
              <Show when={props.terminal}>
                <div class="flex flex-wrap items-center gap-1.5">
                  {OS && (
                    <Chip title={OS}>
                      <OsIcon os={OS} />
                    </Chip>
                  )}
                  <Show when={props.cwd}>
                    {(cwd) => (
                      <Chip
                        title={cwd()}
                        label={homeRelativePath(cwd(), props.home)}
                        icon={Folder01Icon}
                      />
                    )}
                  </Show>
                  <Show when={props.branch}>
                    {(branch) => (
                      <Chip
                        title={`Branch: ${branch()}`}
                        label={branch()}
                        icon={GitBranchIcon}
                      />
                    )}
                  </Show>
                  <Show when={shell()}>
                    {(name) => <Chip label={name()} icon={CommandLineIcon} />}
                  </Show>
                </div>
              </Show>
              <div class="flex items-end gap-2.5">
                <div class="relative min-w-0 flex-1">
                  <Show when={shellPrompt()}>
                    {(prompt) => {
                      const Shell = prompt().Shell;
                      return (
                        <div>
                          <Shell
                            leafId={prompt().leaf}
                            focused
                            cwd={props.cwd}
                          />
                        </div>
                      );
                    }}
                  </Show>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
}
