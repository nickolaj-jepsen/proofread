// Runs apart from main.js, with nothing but what it is given: no imports, no
// host functions, no files.

function changeOf(before, after) {
  if (before === undefined) return "added";
  if (after === undefined) return "removed";
  return before === after ? "same" : "changed";
}

const isObject = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);

const said = (value) =>
  value === undefined || isObject(value) ? undefined : JSON.stringify(value);

function walk(before, after, depth, nodes) {
  const keys = [...new Set([...Object.keys(before ?? {}), ...Object.keys(after ?? {})])];
  for (const key of keys) {
    const [old, now] = [before?.[key], after?.[key]];
    const nested = isObject(old) || isObject(now);
    const change = nested && old !== undefined && now !== undefined
      ? "same"
      : changeOf(said(old), said(now));
    const node = { depth, key, change: nested && old === undefined ? "added" : change };
    // A key that holds others has no value of its own.
    if (said(old) !== undefined) node.before = said(old);
    if (said(now) !== undefined) node.after = said(now);
    nodes.push(node);
    if (nested) {
      walk(isObject(old) ? old : undefined, isObject(now) ? now : undefined, depth + 1, nodes);
    }
  }
}

export default function compare({ path, original, modified }) {
  const [before, after] = [original, modified].map((side) =>
    side === null ? undefined : JSON.parse(side.text),
  );
  const nodes = [];
  // A settings file may carry a small picture, as base64.
  const { icon: oldIcon, ...oldKeys } = before ?? {};
  const { icon: newIcon, ...newKeys } = after ?? {};
  walk(oldKeys, newKeys, 0, nodes);
  const count = (change) => nodes.filter((node) => node.change === change).length;
  const parts = [
    { kind: "tree", title: "Keys", nodes },
    {
      kind: "table",
      title: "In numbers",
      columns: ["Change", "Keys"],
      rows: ["added", "removed", "changed"]
        .filter((change) => count(change) > 0)
        .map((change) => ({ cells: [change, String(count(change))], change })),
    },
    { kind: "rows", rows: [{ text: path, note: "example" }] },
  ];
  if (oldIcon || newIcon) {
    const pictures = { kind: "pictures", title: "Icon" };
    if (oldIcon) pictures.original = oldIcon;
    if (newIcon) pictures.modified = newIcon;
    parts.push(pictures);
  }
  return { summary: `${nodes.length} keys`, parts };
}
