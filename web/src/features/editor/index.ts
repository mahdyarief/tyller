export async function resolveLanguage(path: string) {
  const editor = await import("./lib/languageResolver");
  return editor.resolveLanguage(path);
}
export { editorRegistry } from "./EditorRegistry";
