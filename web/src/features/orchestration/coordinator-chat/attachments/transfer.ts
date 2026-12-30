import {
  type ChatReply_Serialize,
  type ChatRequest,
  commands,
} from "@/core/bindings";
import { invoke } from "@tauri-apps/api/core";
import { chatRequest } from "../chatRequest";

export type Scope = Pick<ChatRequest, "spaceId" | "activationEpoch" | "chatId">;

function decode(data: string, type: string) {
  const raw = atob(data);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
  return new Blob([bytes], { type });
}

export async function nativeImage(path?: string) {
  const file = path ?? (await commands.ptyPasteImage({ kind: "local" }));
  if (!file) return;
  const result = await commands.fsReadBinary(file, { kind: "local" });
  if (result.kind !== "binary") throw Error("large");
  const type = /\.png$/i.test(file)
    ? "image/png"
    : /\.webp$/i.test(file)
      ? "image/webp"
      : "image/jpeg";
  return decode(result.content, type);
}

export async function upload(scope: Scope, generation: number, image: Blob) {
  const header = new TextEncoder().encode(
    `${JSON.stringify({ ...scope, generation })}\n`,
  );
  const frame = new Uint8Array(header.length + image.size);
  frame.set(header);
  frame.set(new Uint8Array(await image.arrayBuffer()), header.length);
  const result = await invoke<ChatReply_Serialize>(
    "coordinator_add_image",
    frame,
  );
  if (result.kind !== "imageAdded" || !result.id) throw Error();
  return result.id;
}

export async function readImage(scope: Scope, turn: string, id: string) {
  const result = await chatRequest(scope, { kind: "readImage", turn, id });
  if (
    result.kind !== "image" ||
    !["image/png", "image/jpeg"].includes(result.mime)
  )
    throw Error();
  return decode(result.data, result.mime);
}
