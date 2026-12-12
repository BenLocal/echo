type Interval = { id: number; startMs: number; endMs: number };

// Archive order is (start, id). The first prefix reaching ms ends at the
// first possible match, even with nested or overlapping speech intervals.
export function segmentLookup(rows: readonly Interval[]): (ms: number) => number | null {
  const ends = new Float64Array(rows.length);
  let end = -Infinity;
  for (let i = 0; i < rows.length; i++) {
    if (i && rows[i].startMs < rows[i - 1].startMs) {
      // Cloud revisions may arrive out of order. Keep display order intact.
      return (ms) => rows.find((s) => s.startMs <= ms && ms <= s.endMs)?.id ?? null;
    }
    ends[i] = end = Math.max(end, rows[i].endMs);
  }
  return (ms) => {
    let lo = 0;
    let hi = rows.length;
    while (lo < hi) {
      const mid = lo + ((hi - lo) >>> 1);
      if (ends[mid] < ms) lo = mid + 1;
      else hi = mid;
    }
    return lo < rows.length && rows[lo].startMs <= ms ? rows[lo].id : null;
  };
}

type Row = { id: number; isBookmarked: boolean };

// SQLite snapshots and final events can arrive in either order. Remember
// acknowledged edits for both paths. AUTOINCREMENT IDs are never reused.
export class TranscriptEdits {
  private changes = new Map<number, boolean | null>();

  clear() { this.changes.clear(); }

  set<T extends Row>(rows: T[], id: number, bookmark: boolean | null) {
    // A delayed bookmark response cannot undo a successful deletion.
    if (this.changes.get(id) === null) return rows;
    this.changes.set(id, bookmark);
    if (bookmark === null) return rows.filter((row) => row.id !== id);
    return rows.map((row) => row.id === id ? { ...row, isBookmarked: bookmark } : row);
  }

  apply<T extends Row>(row: T) {
    const mark = this.changes.get(row.id);
    if (mark === null) return null;
    return mark === undefined || mark === row.isBookmarked ? row : { ...row, isBookmarked: mark };
  }

  merge<T extends Row>(snapshot: T[], before: T[], current: T[]) {
    if (before === current && !this.changes.size) return snapshot;
    const known = new Set(before.map((row) => row.id));
    const merged: T[] = [];
    for (const row of snapshot) {
      known.add(row.id);
      const edited = this.apply(row);
      if (edited) merged.push(edited);
    }
    for (const row of current) if (!known.has(row.id)) merged.push(row);
    return merged;
  }
}

export function appendFinal<T extends { id: number }>(rows: T[], row: T, seen: Set<number>) {
  if (seen.has(row.id)) return rows;
  seen.add(row.id);
  return rows.concat(row);
}

export function clamp(value: number, max = 1) {
  return Math.max(0, Math.min(max, value)) || 0;
}

export function nextSecond(previous: number, elapsedMs: number): number {
  return Number.isFinite(elapsedMs) ? Math.max(previous, Math.floor(elapsedMs / 1000)) : previous;
}

export function acceptsProgress(active: string | null, source: string, dragging: boolean) {
  return !dragging && active === source;
}

// Start a request now and check the returned predicate after awaiting it.
export function latestRequest() {
  let sequence = 0;
  return () => {
    const started = ++sequence;
    return () => started === sequence;
  };
}

export function scrubStep(
  held: number | null,
  event: "down" | "move" | "up" | "leave",
  ratio: number,
) {
  const position = Number.isFinite(ratio) ? clamp(ratio) : held ?? 0;
  const hover = event === "leave" ? null : position;
  if (event === "down" || (event === "move" && held !== null)) {
    return { hover, held: position, seek: null };
  }
  return { hover, held: null, seek: event === "up" && held !== null ? position : held };
}

export function captionTail(lines: readonly { text: string }[], pending: string, limit = 1200) {
  if (!(limit >= 1)) return { final: "", pending: "" };
  const clean = (s: string) => s.replace(/\s+/g, " ").trim();
  const interim = Array.from(clean(pending)).slice(-limit);
  let room = limit - interim.length - (interim.length ? 1 : 0);
  const parts: string[] = [];
  for (let i = lines.length - 1; i >= 0 && room > 0; i--) {
    const tail = Array.from(clean(lines[i].text)).slice(-room);
    if (!tail.length) continue;
    parts.push(tail.join(""));
    room -= tail.length + 1;
  }
  return { final: parts.reverse().join(" "), pending: interim.join("") };
}

export function pageOffset(height: number, content: number, step: number, previous = 0) {
  const overflow = Math.max(0, content - height);
  const next = Math.ceil(Math.max(0, overflow - 0.5) / step) * step;
  return overflow ? Math.min(overflow + step, Math.max(previous, next)) : 0;
}

export function opacityPercent(value: number) {
  return Math.round(clamp(value, 100));
}

// Execute commands in issue order even if an earlier command failed.
export function commandQueue() {
  let pending = Promise.resolve();
  return (command: () => Promise<void>) => {
    const next = pending.then(command);
    pending = next.catch(() => {});
    return next;
  };
}

// A single capturing group lets split() preserve the original case and offsets,
// including characters whose lowercase form has a different UTF-16 length.
export function literalPattern(query: string) {
  const trimmed = query.trim();
  if (!trimmed) return null;
  const literal = trimmed.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp("(" + literal + ")", "iu");
}
