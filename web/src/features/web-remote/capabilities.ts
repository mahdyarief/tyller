/** Single source for which surface offers which control (contract §2.1). */
export type AppCapabilities = Readonly<{
  native: boolean;
  remote: boolean;
  palette: boolean;
  settings: boolean;
  ai: boolean;
  newEditor: boolean;
  gitGraph: boolean;
  shellPicker: boolean;
  splitPanes: boolean;
  openFile: "native" | "readonly";
  sourceControl: "native" | "readonly";
  folderPicker: "native" | "browser";
  resources: "native" | "scoped";
  spaces: Readonly<{
    create: boolean;
    rename: boolean;
    reorder: boolean;
    remove: boolean;
  }>;
  monitorSwitch: boolean;
}>;

export function appCapabilities(input: {
  native: boolean;
  remote: boolean;
}): AppCapabilities {
  const { native, remote } = input;
  // Only /app/ sets `remote`; everything else gets the desktop surfaces.
  const desktop = !remote;
  return {
    native,
    remote,
    palette: desktop,
    settings: desktop,
    ai: desktop,
    newEditor: desktop,
    gitGraph: desktop,
    shellPicker: desktop,
    splitPanes: desktop,
    openFile: desktop ? "native" : "readonly",
    sourceControl: desktop ? "native" : "readonly",
    folderPicker: desktop ? "native" : "browser",
    resources: desktop ? "native" : "scoped",
    spaces: desktop
      ? { create: true, rename: true, reorder: true, remove: true }
      : { create: true, rename: true, reorder: true, remove: true },
    monitorSwitch: remote,
  };
}
