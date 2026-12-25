import ts from "typescript";

const isText = (node: ts.Node): node is ts.LiteralLikeNode =>
  ts.isStringLiteralLike(node) ||
  ts.isTemplateHead(node) ||
  ts.isTemplateMiddleOrTemplateTail(node);

/** Every class text in `node`, following constants of the same file. */
export function classTexts(
  node: ts.Node,
  constants: Map<string, ts.Node>,
  depth = 0,
): string[] {
  if (isText(node)) return [node.text];
  const constant =
    ts.isIdentifier(node) && depth < 3 && constants.get(node.text);
  const found = constant ? classTexts(constant, constants, depth + 1) : [];
  ts.forEachChild(node, (child) => {
    found.push(...classTexts(child, constants, depth));
  });
  return found;
}

/** The constants of a file by name. */
export function constantsOf(root: ts.Node) {
  const constants = new Map<string, ts.Node>();
  const collect = (node: ts.Node) => {
    if (
      ts.isVariableDeclaration(node) &&
      ts.isIdentifier(node.name) &&
      node.initializer
    )
      constants.set(node.name.text, node.initializer);
    ts.forEachChild(node, collect);
  };
  collect(root);
  return constants;
}
