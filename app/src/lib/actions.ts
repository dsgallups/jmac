// Svelte actions for the few values that must be set from script. The CSP's style-src is 'self'
// (ARCHITECTURE §16.4), so no `style=` attribute is ever rendered; these set CSS custom properties
// and sizes through the CSSOM (`element.style.setProperty`), which the CSP allows.

/** Sets CSS custom properties (`{ '--hue': '210' }`) on the element; updates when they change. */
export function cssVars(node: HTMLElement, vars: Record<string, string>) {
  let current: Record<string, string> = {};
  const apply = (next: Record<string, string>) => {
    for (const k of Object.keys(current)) if (!(k in next)) node.style.removeProperty(k);
    for (const [k, v] of Object.entries(next)) node.style.setProperty(k, v);
    current = { ...next };
  };
  apply(vars);
  return { update: apply };
}
