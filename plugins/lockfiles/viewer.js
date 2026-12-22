// Runs on its own, away from the plugin's view: text in, the packages that
// changed out. Each reader gives a list of { name, version, source, order }.

const MOST_ROWS = 400;

function unquoted(value) {
  const text = value.trim();
  const quote = text[0];
  return (quote === '"' || quote === "'") && text.endsWith(quote) ? text.slice(1, -1) : text;
}

// Cargo, uv and poetry write one [[package]] table for each package. Only its
// own keys are read, which are each on one line.
function tomlPackages(text) {
  const packages = [];
  let current = null;
  for (const line of text.split("\n")) {
    if (line.startsWith("[")) {
      current = null;
      if (line.trim() === "[[package]]") {
        current = { name: "", version: "", source: "" };
        packages.push(current);
      }
      continue;
    }
    const found = current && /^(name|version|source)\s*=\s*(.+)$/.exec(line.trimEnd());
    if (!found) continue;
    const [, key, value] = found;
    // uv: source = { registry = "https://pypi.org/simple" }
    const inline = /^\{\s*([\w-]+)\s*=\s*("[^"]*"|'[^']*')/.exec(value);
    current[key] = inline ? `${inline[1]}+${unquoted(inline[2])}` : unquoted(value);
  }
  return packages.filter((it) => it.name);
}

function flakeInputs(text) {
  const { nodes = {}, root = "root" } = JSON.parse(text);
  return Object.entries(nodes)
    .filter(([name, node]) => name !== root && node.locked)
    .map(([name, { locked }]) => {
      const revision = String(locked.rev ?? locked.narHash ?? "").replace(/^sha256-/, "");
      const at = Number(locked.lastModified);
      const day = at > 0 ? ` (${new Date(at * 1000).toISOString().slice(0, 10)})` : "";
      const place = locked.owner
        ? `${locked.host ? `${locked.host}/` : ""}${locked.owner}/${locked.repo}`
        : (locked.url ?? locked.path ?? "");
      return {
        name,
        version: `${revision.slice(0, 8)}${day}`,
        exact: revision,
        source: `${locked.type ?? ""}:${place}`,
        order: at > 0 ? at : null,
      };
    });
}

// Where a package was downloaded from, without what is different for each
// version of it.
function origin(url) {
  const found = /^([\w+.-]+:\/\/[^/]+)/.exec(url ?? "");
  return found ? found[1] : (url ?? "").split("#")[0];
}

function npmPackages(text) {
  const lock = JSON.parse(text);
  const packages = [];
  if (lock.packages) {
    for (const [path, it] of Object.entries(lock.packages)) {
      const at = path.lastIndexOf("node_modules/");
      if (at < 0 || it.link) continue;
      const name = it.name ?? path.slice(at + "node_modules/".length);
      packages.push({ name, version: String(it.version ?? ""), source: origin(it.resolved) });
    }
    return packages;
  }
  const walk = (dependencies) => {
    for (const [name, it] of Object.entries(dependencies ?? {})) {
      packages.push({ name, version: String(it.version ?? ""), source: origin(it.resolved) });
      walk(it.dependencies);
    }
  };
  walk(lock.dependencies);
  return packages;
}

// The keys of `packages:` are `name@version`, before version 6 `/name/version`,
// and may name the peers they were resolved with.
function pnpmPackages(text) {
  const packages = [];
  let inside = false;
  for (const line of text.split("\n")) {
    if (/^\S/.test(line)) {
      inside = line.startsWith("packages:");
      continue;
    }
    const found = inside && /^ {2}(\S.*?):(?:\s*\{\})?\s*$/.exec(line);
    if (!found) continue;
    const key = unquoted(found[1]).replace(/^\//, "").replace(/\(.*$/, "");
    const parts = /^(@[^/]+\/[^@/]+|[^@/]+)[@/](.+)$/.exec(key);
    if (parts) packages.push({ name: parts[1], version: parts[2].replace(/_.*$/, ""), source: "" });
  }
  return packages;
}

// One block for each version, under the ranges that led to it. Yarn 1 writes
// `version "1.2.0"`, later ones `version: 1.2.0` and a `resolution`.
function yarnPackages(text) {
  const packages = [];
  let current = null;
  for (const line of text.split("\n")) {
    if (/^\S.*:\s*$/.test(line) && !line.startsWith("#")) {
      const found = /^"?(@?[^@"\s,]+)@/.exec(line);
      current = found && { name: found[1], version: "", source: "" };
      if (current) packages.push(current);
      continue;
    }
    const found = current && /^ {2}(version|resolved|resolution):? (.+?)\s*$/.exec(line);
    if (!found) continue;
    const value = unquoted(found[2]);
    if (found[1] === "version") current.version = value;
    else if (found[1] === "resolved") current.source = origin(value);
    // `name@npm:1.2.0`, `name@https://example.com/x.git#commit=…`
    else current.source = /^@?[^@]+@(\w+:(?:\/\/[^/]+)?)/.exec(value)?.[1] ?? "";
  }
  return packages.filter((it) => it.source !== "workspace:");
}

// JSON, but for the commas after the last of a list.
function bunPackages(text) {
  const strict = text.replace(/"(?:\\.|[^"\\])*"|,(?=\s*[}\]])/g, (one) => (one === "," ? "" : one));
  return Object.values(JSON.parse(strict).packages ?? {}).flatMap(([held, registry]) => {
    const [, name, version] = /^(@?[^@]+)@(.*)$/.exec(held) ?? [];
    if (!name || version.startsWith("workspace:")) return [];
    return [{ name, version, source: typeof registry === "string" ? origin(registry) : "" }];
  });
}

// A module that is only looked up, and not built from, has just its go.mod.
function goModules(text) {
  return text.split("\n").flatMap((line) => {
    const [name, version] = line.trim().split(/\s+/);
    if (!version || version.endsWith("/go.mod")) return [];
    return [{ name, version, source: "" }];
  });
}

function composerPackages(text) {
  const lock = JSON.parse(text);
  return [...(lock.packages ?? []), ...(lock["packages-dev"] ?? [])].map((it) => {
    const version = String(it.version ?? "");
    const reference = String(it.source?.reference ?? it.dist?.reference ?? "");
    const source = it.source?.url ?? origin(it.dist?.url);
    // A branch keeps its name when it moves to another commit.
    if (!/^dev-|-dev$/.test(version) || !reference) return { name: it.name, version, source };
    const shown = `${version} ${reference.slice(0, 8)}`;
    return { name: it.name, version: shown, exact: reference, source };
  });
}

// Under GEM, GIT and PATH: `remote:`, then each gem at four spaces and what it
// needs at six. A gem built for several platforms is there once for each.
function gemPackages(text) {
  const gems = [];
  let source = "";
  for (const line of text.split("\n")) {
    if (/^\S/.test(line)) source = "";
    const remote = /^ {2}(remote|revision): (.+?)\s*$/.exec(line);
    if (remote) source = source ? `${remote[2]}#${source}` : remote[2];
    const found = source && /^ {4}([^\s(]+) \(([^)]+)\)/.exec(line);
    if (!found) continue;
    const version = found[2].replace(/-(?:x86|x64|aarch64|arm|java|jruby|universal|m[si]).*$/, "");
    gems.push({ name: found[1], version, source });
  }
  return gems;
}

const BY_NAME = {
  "flake.lock": flakeInputs,
  "pnpm-lock.yaml": pnpmPackages,
  "yarn.lock": yarnPackages,
  "bun.lock": bunPackages,
  "go.sum": goModules,
  "composer.lock": composerPackages,
  "Gemfile.lock": gemPackages,
};

function readerFor(path) {
  const name = path.split("/").pop();
  if (BY_NAME[name]) return BY_NAME[name];
  if (name.endsWith(".json")) return npmPackages;
  return tomlPackages;
}

function numbers(version) {
  const found = /^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?([-.\w]*)/.exec(version);
  return found && [Number(found[1]), Number(found[2] ?? 0), Number(found[3] ?? 0), found[4]];
}

// Below zero when `a` is the older one, and null when that cannot be said.
function compareVersions(a, b) {
  if (a.order != null && b.order != null) return a.order - b.order;
  const [left, right] = [numbers(a.version), numbers(b.version)];
  if (!left || !right) return null;
  for (let at = 0; at < 3; at += 1) {
    if (left[at] !== right[at]) return left[at] - right[at];
  }
  if (left[3] === right[3]) return 0;
  // 1.0.0-rc.1 comes before 1.0.0.
  if (left[3].startsWith("-") !== right[3].startsWith("-")) return left[3].startsWith("-") ? -1 : 1;
  return null;
}

// Whether the step may break what uses it: the first number that is not zero.
function isMajor(before, after) {
  if (before.order != null || after.order != null) return false;
  const [left, right] = [numbers(before.version), numbers(after.version)];
  if (!left || !right) return false;
  if (left[0] !== right[0]) return true;
  return left[0] === 0 && (left[1] !== right[1] || (left[1] === 0 && left[2] !== right[2]));
}

const keyOf = (it) => `${it.exact ?? it.version}\n${it.source}`;

function byName(packages) {
  const names = new Map();
  for (const it of packages) {
    const held = names.get(it.name) ?? new Map();
    held.set(keyOf(it), it);
    names.set(it.name, held);
  }
  return names;
}

const oldestFirst = (a, b) => compareVersions(a, b) ?? (a.version < b.version ? -1 : 1);

function changesOf(name, held, holds) {
  const gone = [...held].filter(([key]) => !holds.has(key)).map(([, it]) => it).sort(oldestFirst);
  const come = [...holds].filter(([key]) => !held.has(key)).map(([, it]) => it).sort(oldestFirst);
  const versions = new Set([...holds.values()].map((it) => it.version)).size;
  const had = new Set([...held.values()].map((it) => it.version)).size;
  const changes = [];
  // With several versions of one package, the newest goes with the newest.
  while (gone.length > 0 || come.length > 0) {
    const pairs = gone.length > 0 && come.length > 0;
    const before = pairs || gone.length > come.length ? gone.pop() : null;
    const after = pairs || !before ? come.pop() : null;
    const notes = [];
    let kind = before ? "removed" : "added";
    if (before && after) {
      const step = compareVersions(before, after);
      kind = step === null || step === 0 ? "changed" : step < 0 ? "upgraded" : "downgraded";
      if (kind === "downgraded") notes.push("downgrade");
      if (isMajor(before, after)) notes.push("breaking version");
      if (before.source !== after.source) notes.push("new source");
    }
    changes.push({ name, before, after, kind, notes });
  }
  changes.reverse();
  if (changes.length > 0 && versions > 1 && versions > had) {
    changes[changes.length - 1].notes.push(`now in ${versions} versions`);
  }
  return changes;
}

// The first rows, in this order; then packages held in more versions than before.
const WORTH_A_LOOK = ["new source", "downgrade", "breaking version"];

const ORDER = ["upgraded", "downgraded", "changed", "added", "removed"];

function summaryOf(changes) {
  const counts = ORDER.map((kind) => [kind, changes.filter((it) => it.kind === kind).length]);
  const said = counts.filter(([, count]) => count > 0).map(([kind, count]) => `${count} ${kind}`);
  const breaking = changes.filter((it) => it.notes.includes("breaking version")).length;
  if (breaking > 0) said.push(`${breaking} breaking`);
  return said.length > 0 ? said.join(", ") : "No package changed";
}

export default function compare({ path, original, modified }) {
  const read = readerFor(path);
  const packages = (side) => {
    if (side === null) return new Map();
    if (side.text === undefined) throw new Error("the lockfile is not text");
    return byName(read(side.text));
  };
  const [before, after] = [packages(original), packages(modified)];
  const none = new Map();
  const changes = [...new Set([...before.keys(), ...after.keys()])]
    .sort()
    .flatMap((name) => changesOf(name, before.get(name) ?? none, after.get(name) ?? none));
  const summary = summaryOf(changes);
  if (changes.length === 0) return { summary };

  const weight = (it) => {
    const at = WORTH_A_LOOK.findIndex((note) => it.notes.includes(note));
    if (at >= 0) return at;
    return WORTH_A_LOOK.length + (it.notes.length > 0 ? 0 : 1);
  };
  const rows = [...changes].sort((a, b) => weight(a) - weight(b));
  const tone = { added: "added", removed: "removed" };
  const parts = [
    {
      kind: "table",
      columns: ["Package", "Before", "After"],
      rows: rows.slice(0, MOST_ROWS).map((it) => {
        const row = {
          cells: [it.name, it.before?.version ?? "", it.after?.version ?? ""],
          change: tone[it.kind] ?? "changed",
        };
        return it.notes.length > 0 ? { ...row, note: it.notes.join(", ") } : row;
      }),
    },
  ];
  if (rows.length > MOST_ROWS) {
    parts.push({ kind: "rows", rows: [{ text: `and ${rows.length - MOST_ROWS} more packages` }] });
  }
  return { summary, parts };
}
