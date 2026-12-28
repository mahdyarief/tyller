import WorkspaceFilePanel, {
  type WorkspaceFilePanelProps,
  workspaceFileName,
} from "@/features/sidebar/WorkspaceFilePanel";

export function diagramName(input: string) {
  return workspaceFileName(input, /(\.(?:mmd|mermaid|diag))+$/i, ".mmd");
}

const format = {
  title: "Diagrams",
  singular: "Diagram",
  placeholder: "name.mmd",
  empty: "No Mermaid files found.",
  glob: "**/*.{[mM][mM][dD],[mM][eE][rR][mM][aA][iI][dD]}",
  filename: diagramName,
  starter: () => "flowchart LR\n  A[Start] --> B[Finish]\n",
};

export default function DiagramPanel(props: WorkspaceFilePanelProps) {
  return <WorkspaceFilePanel {...props} format={format} />;
}
