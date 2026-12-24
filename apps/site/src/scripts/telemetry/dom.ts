export const ELEMENT_NODE = 1;

export function isDeniedNodeAccess(error: unknown): boolean {
  return error instanceof Error && error.message === 'Permission denied to access property "nodeType"';
}

export function nodeTypeOf(node: Pick<Node, "nodeType">): number | null {
  try {
    return node.nodeType;
  } catch (error) {
    if (isDeniedNodeAccess(error)) return null;
    throw error;
  }
}

export function targetOf(event: Event): Element | null {
  const target = event.target as Node | null;
  if (!target) return null;
  const type = nodeTypeOf(target);
  if (type == null) return null;
  return type === ELEMENT_NODE ? (target as Element) : target.parentElement;
}
