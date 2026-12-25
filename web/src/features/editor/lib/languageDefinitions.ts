import type { Extension } from "@codemirror/state";
import { LANGUAGES } from "./languageCatalog";

type LanguageLoader = () => Promise<Extension>;

export interface LanguageDefinition {
  name: string;
  extensions: string[];
  loader: LanguageLoader;

  filenames?: string[];
  userSelectable?: boolean;
}

export const ALL_LANGUAGES = [...LANGUAGES]
  .sort((a, b) => a.name.localeCompare(b.name))
  .map((l) => ({ name: l.name, ext: l.extensions[0] }));

export const EXPOSED_LANGUAGES = LANGUAGES.filter((l) => l.userSelectable).map(
  (l) => ({ name: l.name, ext: l.extensions[0] }),
);

export const extensionMap = new Map<string, LanguageDefinition>();

export const filenameMap = new Map<string, LanguageDefinition>();

for (const lang of LANGUAGES) {
  lang.extensions?.forEach((ext) => {
    extensionMap.set(ext.toLowerCase(), lang);
  });
  lang.filenames?.forEach((file) => {
    filenameMap.set(file.toLowerCase(), lang);
  });
}

export { LANGUAGES } from "./languageCatalog";
