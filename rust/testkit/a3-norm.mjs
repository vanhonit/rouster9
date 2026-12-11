// Comparison normalisation shared by a3-diff.mjs and a3-debug-normalise.mjs: one side's trace,
// results, dump and backups as comparable text.
//   - the sandbox paths become <ROOT> and <DATA>;
//   - each UUID becomes <uuid-N>, N by order of first appearance (the same logical value has
//     the same N on both sides: same op list, same call order);
//   - the driver name in the DB driver's log line is dropped;
//   - a table's dump rows are re-sorted after that: the dump script sorts them by their raw
//     text, which is a random order when the keys are the Node side's random UUIDs.
import path from "node:path";

const UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

export const dataDirOf = (root) => path.join(root, "home", ".9router");

function sortDumpRows(lines) {
  const out = [];
  for (let i = 0; i < lines.length; ) {
    if (lines[i].startsWith("R ")) {
      const table = lines[i].split(" ")[1];
      let j = i;
      while (j < lines.length && lines[j].startsWith(`R ${table} `)) j++;
      out.push(...lines.slice(i, j).sort());
      i = j;
    } else {
      out.push(lines[i++]);
    }
  }
  return out;
}

/** One normaliser per side (the UUID numbering is per side). */
export function makeNormaliser() {
  const ids = new Map();
  return (text, root) =>
    sortDumpRows(
      text
        .split(root)
        .join("<ROOT>")
        .split(dataDirOf(root))
        .join("<DATA>")
        .replace(UUID_RE, (m) => {
          if (!ids.has(m)) ids.set(m, `<uuid-${ids.size}>`);
          return ids.get(m);
        })
        .replace(/\[DB\] Driver: [a-z:]+ \|/g, "[DB] Driver: <DRIVER> |")
        .split("\n")
        .filter((l) => !l.startsWith('{"c":"log","args":["[DB] Driver:')),
    ).join("\n");
}
