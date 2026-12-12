// node verification/timeline.mjs (Node.js with built-in TypeScript support)
import assert from "node:assert/strict";
import { performance } from "node:perf_hooks";
import { segmentLookup } from "../src/store/timeline.ts";

const rows = Array.from({ length: 20_000 }, (_, i) => ({
  id: i + 1, startMs: 2000 * i, endMs: 2000 * i + 1900 + (i % 20) * 200,
}));
const positions = Array.from({ length: 2048 }, (_, i) => (i * 918_031) % 40_000_000);

function linear(ms) {
  for (const row of rows) {
    if (ms >= row.startMs && ms <= row.endMs) return row.id;
  }
  return null;
}

const start = performance.now();
const indexed = segmentLookup(rows);
const setup = performance.now() - start;
assert.deepEqual(positions.map(indexed), positions.map(linear));

function time(lookup) {
  const results = [];
  let total = 0;
  for (let i = 0; i < 22; i++) {
    const begin = performance.now();
    for (const ms of positions) total += lookup(ms) ?? 0;
    if (i) results.push((performance.now() - begin) * 1000);
  }
  results.sort((a, b) => a - b);
  return { medianUs: results[10], p95Us: results[19], total };
}

const before = time(linear);
const after = time(indexed);
assert.equal(before.total, after.total);
console.log({ rows: rows.length, lookups: positions.length, setupMs: setup, before, after,
  speedup: before.medianUs / after.medianUs });
