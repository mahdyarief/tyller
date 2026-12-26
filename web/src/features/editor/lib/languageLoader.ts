import type { StreamParser } from "@codemirror/language";
import type { Extension } from "@codemirror/state";

type LanguageLoader = () => Promise<Extension>;

export interface LanguageDefinition {
  name: string;
  extensions: string[];
  loader: LanguageLoader;

  filenames?: string[];
  userSelectable?: boolean;
}

export async function defineLanguage(
  parser: Promise<StreamParser<unknown>>,
): Promise<Extension> {
  const [{ StreamLanguage }, resolvedParser] = await Promise.all([
    import("@codemirror/language"),
    parser,
  ]);
  return StreamLanguage.define(resolvedParser);
}
