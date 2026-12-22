function linesOf(side) {
  const lines = (side?.text ?? "").split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

function count(lines) {
  const counts = new Map();
  for (const line of lines) counts.set(line, (counts.get(line) ?? 0) + 1);
  return counts;
}

function missing(from, others) {
  let missed = 0;
  for (const [line, times] of from) missed += Math.max(0, times - (others.get(line) ?? 0));
  return missed;
}

export default function compare({ original, modified }) {
  const [before, after] = [linesOf(original), linesOf(modified)];
  const [was, is] = [count(before), count(after)];
  const change = `+${missing(is, was)} -${missing(was, is)}`;
  return { summary: `${before.length} lines \u2192 ${after.length} lines (${change})` };
}
