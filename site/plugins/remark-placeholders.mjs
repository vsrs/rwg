// Replaces {{key}} placeholders in text, code blocks and link URLs with
// values from site.config.mjs, so the rwg version and contact addresses
// live in exactly one place. Unknown placeholders are left as-is.
const PATTERN = /\{\{(\w+)\}\}/g;

function substitute(value, vars) {
  return value.replace(PATTERN, (raw, key) => (key in vars ? vars[key] : raw));
}

function walk(node, vars) {
  if (
    typeof node.value === 'string' &&
    (node.type === 'text' || node.type === 'code' || node.type === 'inlineCode')
  ) {
    node.value = substitute(node.value, vars);
  }
  if (node.type === 'link' && typeof node.url === 'string') {
    node.url = substitute(node.url, vars);
  }
  if (Array.isArray(node.children)) {
    for (const child of node.children) walk(child, vars);
  }
}

export function remarkPlaceholders(vars) {
  return (tree) => walk(tree, vars);
}
