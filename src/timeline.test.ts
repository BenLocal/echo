import { describe, expect, test } from "nsh/test";
import { acceptsProgress, appendFinal, TranscriptEdits, captionTail, commandQueue, latestRequest, literalPattern, nextSecond, opacityPercent,
  pageOffset, scrubStep, segmentLookup } from "./store/timeline";
import { ALL_TRAY_METER_ICONS, buildTrayTitle, createTrayMeter,
  quantizeVolumeWithHysteresis, smoothVolume, trayIconForBucket } from "./components/trayMeter";

// Reproduce a failure with just the seed printed by check().
function generate(property: (random: (max: number) => number, check: (ok: boolean) => void) => void) {
  for (let seed = 1; seed <= 120; seed++) {
    let state = seed;
    const random = (max: number) => {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      return Math.floor((state / 4294967296) * max);
    };
    property(random, (ok) => {
      if (!ok) throw new Error("counterexample seed=" + seed + ", state=" + state);
    });
  }
}

describe("generated UI traces", () => {
  test("non-finite measurements cannot poison a later reading or jump", () => {
    for (const value of [NaN, Infinity, -Infinity, Number.MAX_VALUE, -0]) {
      const level = smoothVolume(value, value);
      expect(level >= 0 && level <= 1).toBe(true);
      const icon = trayIconForBucket(value, "fallback", "recording");
      expect(ALL_TRAY_METER_ICONS.includes(icon as string)).toBe(true);
      const opacity = opacityPercent(value);
      expect(opacity >= 0 && opacity <= 100 && Number.isInteger(opacity)).toBe(true);
      const { seek } = scrubStep(0.6, "up", value);
      expect(seek !== null && seek >= 0 && seek <= 1).toBe(true);
    }
    expect(scrubStep(0.6, "up", NaN).seek).toBe(0.6);
    expect(captionTail([{ text: "last" }], "🚀", 0)).toEqual({ final: "", pending: "" });
  });

  test("native lifecycle commands drain in issue order across delays and failures", async () => {
    const jobs: Promise<void>[] = [];
    generate((random, check) => {
      const queue = commandQueue();
      const length = random(32) + 3;
      let active = false;
      let completed = 0;
      for (let id = 0; id < length; id++) {
        const failed = random(4) === 0;
        const ticks = random(5);
        const outcome = queue(async () => {
          check(!active && completed === id);
          active = true;
          for (let n = 0; n < ticks; n++) await Promise.resolve();
          active = false;
          completed++;
          if (failed) throw new Error("rejected");
        });
        jobs.push(outcome.then(() => check(!failed), (err) => check(failed && err.message === "rejected")));
      }
      jobs.push(queue(async () => check(!active && completed === length)));
    });
    await Promise.all(jobs);
  });

  test("snapshots and late finals cannot undo acknowledged edits", () => {
    generate((random, check) => {
      const edits = new TranscriptEdits();
      const rows = Array.from({ length: random(90) + 6 }, (_, id) => ({ id, isBookmarked: false }));
      const before = rows.slice(0, 3);
      const snapshot = rows.slice(0, 4 + random(rows.length - 3));
      const removed = 3 + random(snapshot.length - 3);
      let current = rows.slice(0, removed + 1);
      current = edits.set(current, 1, true);
      current = edits.set(current, 2, null);
      // Delete a row not yet present when the snapshot was requested.
      current = edits.set(current, removed, null);
      current = edits.set(current, removed, true);
      current = edits.merge(snapshot, before, current);
      check(!current.some((r) => r.id === removed));
      // Delete one shown by the snapshot before its event arrives.
      current = edits.set(current, 3, null);
      current = edits.set(current, rows.length - 1, true);
      const seen = new Set(current.map(row => row.id));
      for (const incoming of rows.slice(3)) {
        const row = edits.apply(incoming);
        if (row) current = appendFinal(current, row, seen);
      }
      const expected = rows.filter((r) => ![2, 3, removed].includes(r.id));
      check(current.length === expected.length);
      check(current.every((r, i) => r.id === expected[i].id &&
        r.isBookmarked === (r.id === 1 || r.id === rows.length - 1)));
      edits.clear();
      check(edits.merge(snapshot, before, before) === snapshot);
    });
  });

  test("search never interprets punctuation as syntax or changes the displayed text", () => {
    generate((random, check) => {
      const symbols = Array.from(".*+?^$(){}[|]\\\\😀Aa测");
      const query = Array.from({ length: random(7) + 1 }, () => symbols[random(symbols.length)]).join("");
      const pattern = literalPattern(query)!;
      const parts = ("İ" + query + "👩" + query.toUpperCase()).split(pattern);
      check(parts.length === 5);
      check(parts[0] === "İ" && parts[1] === query && parts[2] === "👩" && parts[3] === query.toUpperCase());
      check(!pattern.test("其它文字"));
      check(literalPattern(" \n \t ") === null);
    });
  });

  test("cursor selects the same first segment across gaps, ties, overlaps and out-of-order results", () => {
    generate((random, check) => {
      const rows = Array.from({ length: random(100) }, (_, id) => {
        const startMs = random(300);
        return { startMs, endMs: startMs + random(100), id };
      });
      for (const list of [rows, [...rows].sort((a, b) => a.startMs - b.startMs)]) {
        const lookup = segmentLookup(list);
        for (let t = -1; t <= 400; t++) {
          check(lookup(t) === (list.find((s) => s.startMs <= t && t <= s.endMs)?.id ?? null));
        }
      }
    });
  });

  test("a click, drag, or exit commits once and other sessions cannot update the cursor", () => {
    generate((random, check) => {
      let held: number | null = null;
      let down = false;
      for (let i = 0; i < 100; i++) {
        const action = (["down", "move", "up", "leave"] as const)[random(4)];
        const result = scrubStep(held, action, (random(201) - 50) / 100);
        const release = action === "up" || action === "leave";
        check((result.seek !== null) === (release && down));
        if (result.seek !== null) check(result.seek >= 0 && result.seek <= 1);
        if (release) down = false;
        if (action === "down") down = true;
        held = result.held;
        check((held !== null) === down);
        check(acceptsProgress("a", "a", down) === !down);
        check(!acceptsProgress("a", "b", down));
      }
      const begin = latestRequest();
      const requests = Array.from({ length: 1 + random(30) }, () => begin());
      for (let i = 0; i < requests.length; i++) check(requests[i]() === (i === requests.length - 1));
    });
  });

  test("captions retain the latest Unicode text and reflow on resize", () => {
    generate((random, check) => {
      const symbols = ["中", "🚀", " ", "\t", "e", "\n", "🌏"];
      const line = () => Array.from({ length: random(160) }, () => symbols[random(symbols.length)]).join("");
      const lines = Array.from({ length: random(40) }, () => ({ text: line() }));
      const pending = line();
      const captions = captionTail(lines, pending);
      const body = [captions.final, captions.pending].filter(Boolean).join(" ");
      const full = [...lines.map((s) => s.text), pending].join(" ").replace(/\s+/g, " ").trim();
      check(Array.from(body).length <= 1200);
      check(full.endsWith(body));
      check(!/[\uD800-\uDFFF]/u.test(body));
      const height = 1 + random(900);
      const content = random(3000);
      const step = 1 + random(120);
      const offset = pageOffset(height, content, step, random(1000));
      const overflow = Math.max(0, content - height);
      check(offset >= overflow - 0.5 && offset <= overflow + step);
      if (content <= height) check(offset === 0);
      const value = random(1600) / 10 - 30;
      check(opacityPercent(value) === Math.min(100, Math.max(0, Math.round(value))));
    });
    expect(captionTail([{ text: "\t " }], "")).toEqual({ final: "", pending: "" });
    expect(captionTail([], "🐈".repeat(1201)).pending).toBe("🐈".repeat(1200));
  });

  test("HUD and tray advance only on a new whole second", () => {
    generate((random, check) => {
      let second = 0;
      let ms = 0;
      let highest = 0;
      for (let i = 0; i < 180; i++) {
        ms += random(180) - 50;
        highest = Math.max(highest, ms);
        second = nextSecond(second, ms);
        check(second === Math.floor(highest / 1000));
        const elapsedText = String(second);
        for (const recState of ["paused", "recording"] as const) {
          check(buildTrayTitle({ recState, elapsedText })?.[1].text === elapsedText);
        }
        check(buildTrayTitle({ recState: "idle", elapsedText }) === undefined);
      }
    });
  });

  test("meter hysteresis, throttling and reset hold for bursty audio", () => {
    generate((random, check) => {
      let now = 0;
      let last = -Infinity;
      let bucket = 0;
      let tick: (() => void) | undefined;
      let due = 0;
      const update = createTrayMeter((next) => {
        check(now - last >= 160);
        check(next !== bucket && next >= 0 && next <= 6);
        last = now;
        bucket = next;
      }, () => now, (callback, delay) => {
        check(tick === undefined);
        tick = callback;
        due = now + delay;
        return () => { tick = undefined; };
      });
      for (let i = 0; i < 100; i++) {
        now += random(101);
        if (tick && due <= now) {
          const run = tick;
          tick = undefined;
          run();
        }
        const raw = (random(180) - 40) / 100;
        const level = smoothVolume(random(100) / 100, raw);
        check(level >= 0 && level <= 1);
        const b = quantizeVolumeWithHysteresis(level, bucket);
        check(quantizeVolumeWithHysteresis(level, b) === b);
        update(raw);
      }
      now += 160;
      update(null);
      check(bucket === 0 && !tick);
    });
    expect(new Set(ALL_TRAY_METER_ICONS).size).toBe(14);
    for (const mode of ["recording", "testing"] as const) {
      for (let i = 0; i <= 6; i++) {
        const uri = trayIconForBucket(i, "idle", mode) as string;
        const png = atob(uri.split(",")[1]);
        expect(png.slice(12, 16)).toBe("IHDR");
        expect([19, 23, 24, 25].map((j) => png.charCodeAt(j))).toEqual([44, 44, 8, 6]);
      }
    }
  });
});
