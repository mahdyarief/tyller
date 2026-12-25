/**
 * Space search filter (row 72): case-insensitive substring match on the
 * space name. An empty query returns every space, so the list shows all
 * spaces until the user types. Pure — no store or props access.
 */
export function filterSpaces<T extends { readonly name: string }>(
  spaces: readonly T[],
  query: string,
): readonly T[] {
  const term = query.trim().toLowerCase();
  if (!term) return spaces;
  return spaces.filter((space) => space.name.toLowerCase().includes(term));
}
