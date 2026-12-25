declare module "virtual:tyller-editor-language-catalog" {
  const catalogue: readonly {
    name: string;
    extensions: readonly string[];
    filenames?: readonly string[];
    userSelectable?: boolean;
  }[];
  export default catalogue;
}
