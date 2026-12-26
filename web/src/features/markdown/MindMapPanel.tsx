import WorkspaceFilePanel, {
  workspaceFileName,
  type WorkspaceFilePanelProps,
} from "@/features/sidebar/WorkspaceFilePanel";

const suffix = ".mm.md";

export function mindMapName(input: string) {
  return workspaceFileName(input, /(?:\.mm\.md)+$/i, suffix);
}

export function mindMapStarter(filename: string) {
  const title = filename.slice(0, -suffix.length);
  return `# ${title}\n\n## Ideas\n\n## Next steps\n`;
}

const format = {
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
