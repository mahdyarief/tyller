import { commands, type WorkspaceEnv } from "@/core/commands";
import WorkspaceFilePanel, {
  type WorkspaceFilePanelProps,
  workspaceFileName,
} from "@/features/sidebar/WorkspaceFilePanel";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

const suffix = ".mm.md";

export function mindMapName(input: string) {
  return workspaceFileName(input, /(?:\.mm\.md)+$/i, suffix);
}

export function mindMapStarter(filename: string) {
  const title = filename.slice(0, -suffix.length);
  return `# ${title}\n\n## Ideas\n\n## Next steps\n`;
}

// The initiating page can refresh immediately. A different device may have
// only this panel open, so also listen for Space directory listing changes.
function watch(root: string, workspace: WorkspaceEnv | null, reload: () => void) {
  const created = (event: Event) => {
    if ((event as CustomEvent<string>).detail === root) reload();
  };
  window.addEventListener("tyller:mind-map-created", created);
  let closed = false;
  let stop: (() => void) | undefined;
  async function subscribe() {
    if (!commands.fsWatchAdd || workspace?.kind === "ssh") return;
    const off = await getCurrentWebviewWindow().listen<{ paths: string[] }>("fs:changed", ({ payload }) => {
      if (!closed && payload.paths.includes(root)) reload();
    });
    if (closed) return off();
    stop = off;
    await commands.fsWatchAdd([root], [], workspace);
    const remove = () => void commands.fsWatchRemove([root], [], workspace).catch(() => {});
    if (closed) remove();
    else stop = () => { off(); remove(); };
  }
  void subscribe().catch(() => {});
  return () => {
    closed = true;
    stop?.();
    window.removeEventListener("tyller:mind-map-created", created);
  };
}

const format = {
  watch,
  title: "Mind maps",
  singular: "Mind map",
  placeholder: "name.mm.md",
  empty: "No mind maps found.",
  glob: "**/*.[mM][mM].[mM][dD]",
  filename: mindMapName,
  starter: mindMapStarter,
};

export default function MindMapPanel(props: WorkspaceFilePanelProps) {
  return <WorkspaceFilePanel {...props} format={format} />;
}
