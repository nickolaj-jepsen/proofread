// Reads the fixture's own record format: `PRR1`, a version byte, a
// little-endian field count, then length-prefixed keys and values.
const MAGIC = [0x50, 0x52, 0x52, 0x31]; // "PRR1"

// A record of short fields happens to be text, and is given as such.
const bytesOf = (side) =>
  side.bytes ?? Uint8Array.from(side.text, (character) => character.charCodeAt(0));

// FNV-1a over the supplied bytes.
function digest(bytes) {
  let hash = 0x811c9dc5;
  for (const byte of bytes) hash = Math.imul(hash ^ byte, 0x01000193) >>> 0;
  return hash.toString(16).padStart(8, "0");
}

function fieldsOf(bytes) {
  if (MAGIC.some((byte, index) => bytes[index] !== byte)) throw new Error("not a PRR1 record");
  if (bytes[4] !== 1) throw new Error(`unsupported record version ${bytes[4]}`);
  let at = 7;
  const take = (length) => {
    if (at + length > bytes.length) throw new Error("truncated record");
    at += length;
    return bytes.subarray(at - length, at);
  };
  const text = (length) => {
    let value = "";
    for (const byte of take(length)) value += String.fromCharCode(byte);
    return value;
  };
  const fields = new Map();
  for (let left = bytes[5] | (bytes[6] << 8); left > 0; left -= 1) {
    const key = text(take(1)[0]);
    const [low, high] = take(2);
    fields.set(key, text(low | (high << 8)));
  }
  if (at !== bytes.length) throw new Error("trailing record bytes");
  return fields;
}

export default function compare({ original, modified }) {
  const [before, after] = [original, modified].map((side) =>
    side === null ? new Uint8Array() : bytesOf(side),
  );
  const [was, is] = [before, after].map((bytes) =>
    bytes.length === 0 ? new Map() : fieldsOf(bytes),
  );
  const rows = [];
  for (const key of new Set([...was.keys(), ...is.keys()])) {
    const [old, now] = [was.get(key) ?? "", is.get(key) ?? ""];
    if (old !== now) {
      rows.push({ text: `${key}: ${old} \u2192 ${now}`.slice(0, 200), change: "changed" });
    }
  }
  const summary = `${rows.length} changed fields`;
  rows.push({ text: `original ${digest(before)} \u00b7 modified ${digest(after)}` });
  return { summary, parts: [{ kind: "rows", rows }] };
}
