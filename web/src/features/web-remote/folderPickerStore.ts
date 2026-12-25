import { createSignal } from "solid-js";

export type FolderPickerRequest = {
  spaceId: string;
  start?: string;
  resolve: (path: string | null) => void;
};

const [request, setRequest] = createSignal<FolderPickerRequest | null>(null);

/** Active remote folder picker, or null (§9.2). Mounted once in App.tsx. */
export const folderPickerRequest = request;

export function pickRemoteFolder(spaceId: string, start?: string): Promise<string | null> {
  return new Promise((resolve) => {
    request()?.resolve(null);
    setRequest({ spaceId, start, resolve });
  });
}

export function settleFolderPicker(path: string | null) {
  const current = request();
  if (!current) return;
  setRequest(null);
  current.resolve(path);
}
