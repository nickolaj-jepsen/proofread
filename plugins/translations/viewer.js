// Runs on its own, away from the plugin's view: two gettext files in, the
// strings that changed out.

const MOST_ROWS = 400;
const MOST_LETTERS = 300;

const ESCAPES = { n: "\n", t: "\t", r: "\r" };

const unescaped = (text) => text.replace(/\\(.)/g, (_, one) => ESCAPES[one] ?? one);

// Read by its lines, so that what a merge left in it, or a line nobody can
// read, costs no more than itself.
function stringsOf(text) {
  const strings = new Map();
  let [entry, field] = [null, null];
  let isFuzzy = false;
  const finish = () => {
    // The one without an id holds the file's own headers.
    if (entry?.id) strings.set(`${entry.context ?? ""}\u0004${entry.id}`, entry);
    [entry, field] = [null, null];
  };
  const begin = () => {
    finish();
    entry = { context: null, id: null, plural: null, said: [], fuzzy: isFuzzy };
    isFuzzy = false;
  };
  const add = (more) => {
    if (typeof field === "number") entry.said[field] = (entry.said[field] ?? "") + more;
    else entry[field] = (entry[field] ?? "") + more;
  };
  for (const line of text.split("\n")) {
    if (line.startsWith("#")) {
      // A comment belongs to the string after it; #~ is one no longer used.
      if (entry && entry.said.length > 0) finish();
      if (line.startsWith("#,") && /\bfuzzy\b/.test(line)) isFuzzy = true;
      if (line.startsWith("#~")) isFuzzy = false;
      continue;
    }
    const found = /^\s*(?:(msgctxt|msgid_plural|msgid|msgstr)(?:\[(\d{1,2})\])?\s*)?"(.*)"\s*$/.exec(
      line,
    );
    if (!found) continue;
    const [, keyword, index, quoted] = found;
    if (keyword === "msgctxt" || (keyword === "msgid" && (!entry || entry.id !== null))) begin();
    if (!entry) continue;
    if (keyword === "msgctxt") field = "context";
    if (keyword === "msgid") field = "id";
    if (keyword === "msgid_plural") field = "plural";
    if (keyword === "msgstr") field = Number(index ?? 0);
    if (field !== null) add(unescaped(quoted));
  }
  finish();
  return strings;
}

const isTranslated = (it) =>
  it.said.length > 0 && Array.from(it.said, (one) => one ?? "").every((one) => one !== "");

const cut = (text) => (text.length > MOST_LETTERS ? `${text.slice(0, MOST_LETTERS)}\u2026` : text);

const saidBy = (it) => (it ? cut(Array.from(it.said, (one) => one ?? "").join(" | ")) : "");

export default function compare({ path, original, modified }) {
  const read = (side) => {
    if (side === null) return new Map();
    if (side.text === undefined) throw new Error("the file is not in UTF-8");
    return stringsOf(side.text);
  };
  const [before, after] = [read(original), read(modified)];
  // A template holds the strings to translate, and no translation.
  const isTemplate = path.endsWith(".pot");
  const changes = [];
  for (const key of new Set([...after.keys(), ...before.keys()])) {
    const [old, now] = [before.get(key), after.get(key)];
    const isSame =
      old &&
      now &&
      old.fuzzy === now.fuzzy &&
      old.plural === now.plural &&
      saidOf(old) === saidOf(now);
    if (isSame) continue;
    const notes = [];
    if (now && !isTemplate) {
      if (!isTranslated(now)) notes.push("not translated");
      else if (now.fuzzy) notes.push("fuzzy");
    }
    const it = now ?? old;
    const text = it.plural === null ? it.id : `${it.id} | ${it.plural}`;
    changes.push({
      kind: !old ? "added" : !now ? "removed" : "changed",
      cells: [cut(it.context === null ? text : `${text} (${it.context})`), saidBy(old), saidBy(now)],
      notes,
    });
  }
  const count = (kind) => changes.filter((it) => it.kind === kind).length;
  const noted = (note) => changes.filter((it) => it.notes.includes(note)).length;
  const summary = [
    [count("changed"), "changed"],
    [count("added"), "added"],
    [count("removed"), "removed"],
    [noted("not translated"), "not translated"],
    [noted("fuzzy"), "fuzzy"],
  ]
    .filter(([many]) => many > 0)
    .map(([many, word]) => `${many} ${word}`)
    .join(", ");
  if (changes.length === 0) return { summary: "No string changed" };

  // What needs a look comes first.
  const rows = [...changes].sort((a, b) => Number(b.notes.length > 0) - Number(a.notes.length > 0));
  // A template's translations are all empty.
  const columns = isTemplate ? ["Text"] : ["Text", "Before", "After"];
  const parts = [
    {
      kind: "table",
      columns,
      rows: rows.slice(0, MOST_ROWS).map((it) => {
        const row = { cells: it.cells.slice(0, columns.length), change: it.kind };
        return it.notes.length > 0 ? { ...row, note: it.notes.join(", ") } : row;
      }),
    },
  ];
  if (rows.length > MOST_ROWS) {
    parts.push({ kind: "rows", rows: [{ text: `and ${rows.length - MOST_ROWS} more strings` }] });
  }
  return { summary, parts };
}

function saidOf(it) {
  return JSON.stringify(Array.from(it.said, (one) => one ?? ""));
}
