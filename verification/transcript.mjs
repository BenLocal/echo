// Run the real TypeScript merge, event and edit functions under every shuffle
// of two ordered finals, one snapshot and three serialized edit commands.
import assert from "node:assert/strict";
import { TranscriptEdits, appendFinal } from "../src/store/timeline.ts";

let checked = 0;

function replay(steps) {
  const edits = new TranscriptEdits();
  const seen = new Set();
  const db = new Map();
  const before = [];
  let visible = before, snapshot, final, reply;
  for (const op of steps) {
    if (op === "insert") {
      final = { id: (final?.id ?? 0) + 1, isBookmarked: false };
      db.set(final.id, final);
    } else if (op === "notify") {
      const row = edits.apply(final);
      if (row) visible = appendFinal(visible, row, seen);
    } else if (op === "read") {
      snapshot = Array.from(db.values());
    } else if (op === "merge") {
      visible = edits.merge(snapshot, before, visible);
      for (const row of visible) seen.add(row.id);
    } else if (op === "ack") {
      if (reply) {
        if (reply[1] === null) seen.delete(reply[0]);
        visible = edits.set(visible, ...reply);
      }
      reply = undefined;
    } else {
      // A menu command can address a row before notification. A row button
      // requires the row to be visible. All successful DB changes get a reply.
      const row = op === "latest" ? Array.from(db.values()).at(-1) : visible[0];
      if (!row || !db.has(row.id)) continue;
      const mark = op === "delete" ? null : op === "latest" || !db.get(row.id).isBookmarked;
      if (mark === null) db.delete(row.id);
      else db.set(row.id, { ...row, isBookmarked: mark });
      reply = [row.id, mark];
    }
  }
  assert.deepEqual(visible, Array.from(db.values()), steps.join(" → "));
  checked++;
}

function interleave(programs, remaining, trace = []) {
  if (!remaining) return replay(trace);
  for (const program of programs) {
    if (!program.length) continue;
    trace.push(program.pop());
    interleave(programs, remaining - 1, trace);
    program.push(trace.pop());
  }
}

const commands = ["delete", "toggle", "latest"];
for (const first of commands) {
  for (const second of commands) {
    if (first === second) continue;
    const third = commands.find(x => x !== first && x !== second);
    const programs = [
      ["insert", "notify", "insert", "notify"],
      ["read", "merge"],
      [first, "ack", second, "ack", third, "ack"],
    ];
    interleave(programs.map(p => p.reverse()), 12);
  }
}
assert.equal(checked, 83160);
console.log("TypeScript transcript schedules checked", checked);
