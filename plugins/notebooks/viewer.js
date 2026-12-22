// Runs on its own, away from the plugin's view: two notebooks in, the cells
// that changed out. Execution counts and metadata are left out.

// What an answer may hold is Proofread's to say; these stay under it.
const MOST_PARTS = 60;
const MOST_PICTURES = 8;
const MOST_PICTURE_LETTERS = 6_000_000;

// Above this many pairs of cells to choose between, they are paired in order.
const MOST_PAIRS = 1_000_000;

// The share of their words two cells have in common when one is an edit of the
// other.
const ALIKE = 0.4;

const PICTURES = ["image/png", "image/jpeg", "image/svg+xml", "image/webp", "image/gif"];

const joined = (value) =>
  Array.isArray(value) ? value.join("") : typeof value === "string" ? value : "";

// As a terminal leaves it: no colours, and of a progress bar only its end. The
// addresses of objects are new in every run.
function plain(text) {
  return text
    .replace(/\u001b\[[0-9;?]*[A-Za-z]/g, "")
    .split("\n")
    .map((line) => line.replace(/\r+$/, "").split("\r").pop())
    .join("\n")
    .replace(/ at 0x[0-9a-fA-F]+/g, "");
}

function pictureOf(data) {
  for (const type of PICTURES) {
    if (data[type] === undefined) continue;
    const text = joined(data[type]);
    if (type === "image/svg+xml") {
      const at = text.indexOf("<");
      return at < 0 ? null : text.slice(at);
    }
    const encoded = text.replace(/\s+/g, "");
    const isBase64 = encoded.length % 4 === 0 && !/[^A-Za-z0-9+/=]/.test(encoded);
    return isBase64 && encoded.length > 0 ? encoded : null;
  }
  return null;
}

function outputsOf(cell) {
  let text = "";
  const pictures = [];
  const say = (more) => {
    if (text !== "" && !text.endsWith("\n")) text += "\n";
    text += more;
  };
  for (const output of cell.outputs ?? []) {
    if (output.output_type === "stream") {
      text += joined(output.text);
    } else if (output.output_type === "error") {
      say(`${output.ename ?? "Error"}: ${output.evalue ?? ""}`);
    } else {
      const data = output.data ?? {};
      const picture = pictureOf(data);
      if (picture !== null) pictures.push(picture);
      else if (data["text/plain"] !== undefined) say(joined(data["text/plain"]));
      else if (Object.keys(data).length > 0) say(`(${Object.keys(data).join(", ")})`);
    }
  }
  return { text: plain(text), pictures };
}

function cellsOf(side) {
  if (side === null) return [];
  if (side.text === undefined) throw new Error("the notebook is not text");
  // An empty file is what a new notebook can be before it is first saved.
  if (side.text.trim() === "") return [];
  const notebook = JSON.parse(side.text);
  if (!Array.isArray(notebook.cells)) {
    throw new Error("it has no list of cells, as notebooks before format 4 do not");
  }
  return notebook.cells.map((cell, index) => ({
    number: index + 1,
    id: cell.id ?? null,
    kind: cell.cell_type ?? "code",
    source: joined(cell.source),
    ...outputsOf(cell),
  }));
}

const isSame = (a, b) =>
  (a.id !== null && a.id === b.id) || (a.kind === b.kind && a.source === b.source);

function wordsOf(cell) {
  const counts = new Map();
  let total = 0;
  for (const word of cell.source.slice(0, 20_000).match(/\w+|[^\s\w]/g) ?? []) {
    counts.set(word, (counts.get(word) ?? 0) + 1);
    total += 1;
  }
  return { counts, total };
}

function likeness(a, b) {
  if (a.total + b.total === 0) return 1;
  let common = 0;
  for (const [word, count] of a.counts) common += Math.min(count, b.counts.get(word) ?? 0);
  return (2 * common) / (a.total + b.total);
}

// The pairs that rise on both sides and are worth the most together, where
// `worth` is zero for two that do not go together.
function bestPairs(before, after, worth) {
  const width = after.length + 1;
  const best = new Float64Array((before.length + 1) * width);
  for (let old = before.length - 1; old >= 0; old -= 1) {
    for (let now = after.length - 1; now >= 0; now -= 1) {
      const value = worth(old, now);
      best[old * width + now] = Math.max(
        value > 0 ? value + best[(old + 1) * width + now + 1] : 0,
        best[(old + 1) * width + now],
        best[old * width + now + 1],
      );
    }
  }
  const pairs = [];
  let [old, now] = [0, 0];
  while (old < before.length && now < after.length) {
    const here = best[old * width + now];
    const value = worth(old, now);
    if (value > 0 && here === value + best[(old + 1) * width + now + 1]) {
      pairs.push([before[old], after[now]]);
      old += 1;
      now += 1;
    } else if (here === best[(old + 1) * width + now]) {
      old += 1;
    } else {
      now += 1;
    }
  }
  return pairs;
}

// What lies between two pairs, where an edited cell is found by its words.
function pairEdited(before, after) {
  if (before.length * after.length > MOST_PAIRS / 100) {
    return before.slice(0, after.length).map((cell, at) => [cell, after[at]]);
  }
  const [old, now] = [before.map(wordsOf), after.map(wordsOf)];
  return bestPairs(before, after, (a, b) => {
    // Code that became prose is another cell, unless it is word for word the same.
    if (before[a].kind !== after[b].kind) return before[a].source === after[b].source ? 1 : 0;
    const value = likeness(old[a], now[b]);
    return value >= ALIKE ? value : 0;
  });
}

// Every cell of both sides, in the order of the new one: [before, after], with
// null for one that is not there.
function align(before, after) {
  let start = 0;
  while (start < before.length && start < after.length && isSame(before[start], after[start])) {
    start += 1;
  }
  let [oldEnd, newEnd] = [before.length, after.length];
  while (oldEnd > start && newEnd > start && isSame(before[oldEnd - 1], after[newEnd - 1])) {
    oldEnd -= 1;
    newEnd -= 1;
  }
  const [old, now] = [before.slice(start, oldEnd), after.slice(start, newEnd)];
  const same =
    old.length * now.length > MOST_PAIRS
      ? []
      : bestPairs(old, now, (a, b) => (isSame(old[a], now[b]) ? 1 : 0));
  const pairs = new Map();
  for (let at = 0; at < start; at += 1) pairs.set(after[at], before[at]);
  for (let at = 0; at < before.length - oldEnd; at += 1) {
    pairs.set(after[newEnd + at], before[oldEnd + at]);
  }
  for (const [cell, held] of same) pairs.set(held, cell);
  // A cell that was moved is not among the pairs that rise on both sides.
  const taken = new Set(pairs.values());
  const gone = before.filter((cell) => !taken.has(cell));
  for (const cell of after) {
    if (pairs.has(cell) || (cell.id === null && cell.source.trim() === "")) continue;
    const at = gone.findIndex((held) => isSame(held, cell));
    if (at < 0) continue;
    const [held] = gone.splice(at, 1);
    pairs.set(cell, held);
    taken.add(held);
  }
  let [olds, news, from] = [[], [], 0];
  const settle = () => {
    for (const [cell, held] of pairEdited(olds, news)) {
      pairs.set(held, cell);
      taken.add(cell);
    }
    [olds, news] = [[], []];
  };
  const isRising = new Set(same.map(([, held]) => held));
  for (let at = start; at < newEnd; at += 1) {
    const cell = after[at];
    if (!pairs.has(cell)) news.push(cell);
    if (!isRising.has(cell)) continue;
    const until = before.indexOf(pairs.get(cell));
    olds = before.slice(Math.max(from, start), until).filter((it) => !taken.has(it));
    settle();
    from = until + 1;
  }
  olds = before.slice(Math.max(from, start), oldEnd).filter((it) => !taken.has(it));
  settle();

  const all = [];
  let next = 0;
  const removedUntil = (number) => {
    for (; next < before.length && before[next].number < number; next += 1) {
      if (!taken.has(before[next])) all.push([before[next], null]);
    }
  };
  let reached = 0;
  for (const cell of after) {
    const held = pairs.get(cell) ?? null;
    if (held && held.number > reached) {
      removedUntil(held.number);
      reached = held.number;
    }
    all.push([held, cell]);
  }
  removedUntil(Infinity);
  return all;
}

// A cell is moved when it is not where the cells about it went.
function movedOf(pairs) {
  const held = pairs.filter(([before, after]) => before && after);
  const width = held.length;
  // The longest run that rises, by the usual piles.
  const piles = [];
  const previous = new Array(width).fill(-1);
  held.forEach(([before], at) => {
    let [low, high] = [0, piles.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (held[piles[middle]][0].number < before.number) low = middle + 1;
      else high = middle;
    }
    if (low > 0) previous[at] = piles[low - 1];
    piles[low] = at;
  });
  const stays = new Set();
  for (let at = piles.length > 0 ? piles[piles.length - 1] : -1; at >= 0; at = previous[at]) {
    stays.add(at);
  }
  return new Set(held.filter((_, at) => !stays.has(at)).map(([, after]) => after));
}

function textPart(title, before, after) {
  const part = { kind: "text", title };
  if (before !== null) part.original = before;
  if (after !== null) part.modified = after;
  return part;
}

export default function compare({ original, modified }) {
  const pairs = align(cellsOf(original), cellsOf(modified));
  const moved = movedOf(pairs);
  const counts = { changed: 0, added: 0, removed: 0, moved: 0, output: 0 };
  const parts = [];
  let [pictures, letters, passed, unseen] = [0, 0, 0, 0];

  for (const [before, after] of pairs) {
    const cell = after ?? before;
    const isEdited =
      !before || !after || before.source !== after.source || before.kind !== after.kind;
    const said = [before?.text ?? "", after?.text ?? ""];
    const drawn = [before?.pictures ?? [], after?.pictures ?? []];
    const places = Array.from({ length: Math.max(drawn[0].length, drawn[1].length) }, (_, at) => at)
      .filter((at) => drawn[0][at] !== drawn[1][at]);
    const hasOtherOutput = said[0] !== said[1] || places.length > 0;
    const isMoved = moved.has(after);
    if (!isEdited && !hasOtherOutput && !isMoved) continue;

    if (!before) counts.added += 1;
    else if (!after) counts.removed += 1;
    else if (isEdited) counts.changed += 1;
    else if (hasOtherOutput) counts.output += 1;
    if (isMoved) counts.moved += 1;

    if (parts.length + 2 + places.length > MOST_PARTS) {
      passed += 1;
      continue;
    }
    const words = [`Cell ${cell.number}`];
    if (cell.kind !== "code") words.push(cell.kind);
    if (before && after && before.kind !== after.kind) words.push(`was ${before.kind}`);
    if (!before) words.push("added");
    if (!after) words[0] = `Cell ${cell.number} before`;
    if (!after) words.push("removed");
    if (isMoved) words.push(`moved from ${before.number}`);
    const title = words.join(" \u00b7 ");
    const isEmpty = (before?.source ?? "") === "" && (after?.source ?? "") === "";
    if (isEdited && !isEmpty) {
      parts.push(textPart(title, before?.source ?? null, after?.source ?? null));
    } else if (isMoved || isEdited) {
      const text = cell.source.split("\n", 1)[0].slice(0, 200) || "(empty)";
      const change = !before ? "added" : !after ? "removed" : "same";
      parts.push({ kind: "rows", title, rows: [{ text, change }] });
    }
    const outputTitle = `${isEdited || isMoved ? `Cell ${cell.number}` : title} \u00b7 output`;
    if (said[0] !== said[1]) {
      parts.push(textPart(outputTitle, said[0] || null, said[1] || null));
    }
    for (const at of places) {
      const [old, now] = [drawn[0][at], drawn[1][at]];
      const size = (old?.length ?? 0) + (now?.length ?? 0);
      if (pictures === MOST_PICTURES || letters + size > MOST_PICTURE_LETTERS) {
        unseen += 1;
        continue;
      }
      pictures += 1;
      letters += size;
      const part = { kind: "pictures", title: outputTitle };
      if (old !== undefined) part.original = old;
      if (now !== undefined) part.modified = now;
      parts.push(part);
    }
  }

  const rest = [];
  if (passed > 0) rest.push({ text: `and ${passed} more cells` });
  if (unseen > 0) rest.push({ text: `and ${unseen} more pictures` });
  if (rest.length > 0) parts.push({ kind: "rows", rows: rest });

  const summary = [
    [counts.changed, "changed"],
    [counts.added, "added"],
    [counts.removed, "removed"],
    [counts.moved, "moved"],
    [counts.output, "with other output"],
  ]
    .filter(([count]) => count > 0)
    .map(([count, word], at) => `${count}${at > 0 ? "" : count === 1 ? " cell" : " cells"} ${word}`);
  return {
    summary: summary.join(", ") || "No cell changed, only run counts or metadata",
    parts,
  };
}
