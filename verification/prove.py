"""Z3 checks of Echo's transition models. Run with python3 verification/prove.py."""
from z3 import (
    And, Array, Bool, BoolSort, Bools, If, Implies, IntSort, Ints, Not, Or,
    RealVal, Select, Solver, Store, sat, unsat, Reals, Strings, Length, Contains, BitVecs,
)

proved = 0
examples = 0


def check(name, assumptions, claim, *, witness=False):
    """Reject unknown, vacuous preconditions and unexpected SAT/UNSAT results."""
    global proved, examples
    s = Solver()
    s.set(timeout=10_000)
    s.add(*assumptions)
    if s.check() != sat:
        raise RuntimeError(f"invalid or undecided domain for {name}")
    s.add(Not(claim))
    result = s.check()
    if result == unsat and not witness:
        proved += 1
        print(f"UNSAT  {name}")
    elif result == sat and witness:
        examples += 1
        print(f"SAT    {name}  {s.model()}")
    else:
        detail = s.model() if result == sat else s.reason_unknown()
        raise RuntimeError(f"{name}: {result} {detail}")


def archive():
    n, marks, old, new = Ints("rows marks old_flag new_flag")
    valid = [n >= 0, marks >= 0, marks <= n, new >= 0, new <= 1]
    member = valid + [old >= 0, old <= 1, old <= marks, 1 - old <= n - marks]
    # Counts start at zero. A move is a delete followed by an insert.
    for op, domain, total, marked in [
        ("insert", valid, n + 1, marks + new),
        ("delete", member, n - 1, marks - old),
        ("update", member, n, marks - old + new),
        ("toggle", member, n, marks + 1 - 2 * old),
    ]:
        check("summary " + op, domain, And(marked >= 0, marked <= total))
    check("bookmark involution", member, marks + 1 - 2 * old + 1 - 2 * (1 - old) == marks)
    # Treat membership in the FTS index and the content table as sets of rowids.
    content = Array("content", IntSort(), BoolSort())
    index = Array("index", IntSort(), BoolSort())
    row_id, other = Ints("row_id other")
    live, = Bools("live")
    rows = Store(content, row_id, live)
    fts = Store(index, row_id, live)
    check("index membership after matching mutations", [content == index],
          And(rows == fts, Select(fts, row_id) == live,
              Implies(row_id != other, Select(fts, other) == Select(index, other))))

    length, pos, width = Ints("length pos width")
    short = [pos >= 0, width >= 1, width <= 2, pos + width <= length]
    prefix = pos + 3 <= length
    check("two trailing spaces give every short match a trigram", short, pos + 3 <= length + 2)
    # The final symbol of a trimmed, nonempty query cannot be a padding space.
    final, space = Ints("last_symbol space_symbol")
    check("padding cannot produce a new literal match",
          [length >= 0, pos >= 0, width >= 1, pos + width <= length + 2,
           space == 32, final != space, Implies(pos + width > length, final == space)],
          pos + width <= length)
    check("trigram prefixes alone miss final characters", short + [length >= 3], prefix, witness=True)
    # Validity of the counts is independent of row ordering. Equality to the
    # reference list is a second inductive obligation, including moved rows.
    recorded, flags, rest, rest_flags = Ints("recorded flags rest rest_flags")
    check("triggers agree with replacing a member in the list",
          member + [recorded == n, flags == marks, n == rest + 1, marks == rest_flags + old],
          And(recorded - 1 == rest, flags - old == rest_flags,
              flags - old + new == rest_flags + new))
    # Operate on folded strings. Which side is selected can vary freely
    # with sparse rowids; checking the complete phrase remains necessary.
    left, right, gram, rest = Strings("left right gram rest_text")
    for side, query in [("prefix", gram + rest), ("suffix", rest + gram)]:
        check(f"anchor {side} is necessary for a true match", [Length(gram) == 3],
              Contains(left + query + right, gram))
    check("a trigram alone can accept an unrelated phrase",
          [Length(gram) == 3, Length(rest) == 1, Contains(left, gram)],
          Contains(left, gram + rest), witness=True)

    # A sample guides planning only. Even a permutation of the offsets
    # can miss a phrase present in half the rows of a periodic archive.
    a, b, step = Ints("stratum_a stratum_b stratum_width")
    phase = (11 * a) % 19
    check("the planner visits every phase exactly once",
          [0 <= a, a < b, b < 19], phase != (11 * b) % 19)
    check("the sample offset stays inside its stratum",
          [0 <= a, a < 19, step > 0], And(0 <= step * phase / 19, step * phase / 19 < step))
    positions = [1 + j * step + step * ((j * 11) % 19) / 19 for j in range(19)]
    check("all 19 probes can miss every even rowid", [step == (723 - 1) // 19],
          Or(*[pos % 2 == 0 for pos in positions]), witness=True)

    # A page of hits cannot safely supply all matching session IDs.
    rows, sessions = Ints("first_session_hits matching_sessions")
    check("first page can omit a matching session", [rows >= 1, sessions == 2],
          If(rows >= 200, 1, 2) == sessions, witness=True)

    # A transaction reads a single prefix of the commit log. For a query
    # matching every insertion, a second snapshot can expose a different count.
    commits, before, between = Ints("initial_rows before_reads between_reads")
    domain = [commits >= 0, before >= 0, between >= 0, commits + before + between <= 200]
    size = commits + before
    check("two commands may disagree about a concurrent insert", domain,
          size == size + between, witness=True)
    # An insert or a move expands the destination interval. On deletion or
    # moving out, every surviving member still satisfies the same bounds.
    low, high, member_id, incoming = Ints("min_id max_id existing_id incoming_id")
    lo = If(incoming < low, incoming, low)
    hi = If(incoming > high, incoming, high)
    check("archive bounds enclose both existing and incoming members",
          [low <= member_id, member_id <= high], And(lo <= member_id, member_id <= hi,
                                                     lo <= incoming, incoming <= hi))
    check("an intervening ID need not belong to the session",
          [low < incoming, incoming < high], Or(incoming == low, incoming == high), witness=True)
    # The reverse scan maps signed SQLite rowids into an ascending key space.
    a, b, x = BitVecs("lo_id hi_id row_id", 64)
    check("signed negation cannot always reverse rowid order", [a < b], -b < -a, witness=True)
    check("bitwise complement reverses all signed rowids", [a < b], ~b < ~a)
    check("reverse scan preserves inclusive membership and recovers the rowid",
          [a <= b], And(And(a <= x, x <= b) == And(~b <= ~x, ~x <= ~a), ~~x == x))
    # The unread suffix starts strictly after the upper bound. A true
    # candidate cannot still be there, even after scanning some higher range.
    unread, candidate = Ints("first_unread posting_id")
    check("lazy posting scan has materialized every possible match",
          [low <= candidate, candidate <= high, unread > high], candidate < unread)
    # Binary partition points delimit the loaded postings. The sort order is
    # specified only for positions on the appropriate side of each partition.
    first, end, i, length = Ints("left_partition right_partition posting_position posting_count")
    check("inclusive archive bounds correspond to a half-open candidate slice", [
        low <= high, 0 <= first, first <= length, 0 <= end, end <= length,
        0 <= i, i < length, (i < first) == (candidate < low), (i < end) == (candidate <= high),
    ], And(i >= first, i < end) == And(candidate >= low, candidate <= high))
    recent, earlier, start1, start2 = Ints("new_session old_session new_offset old_offset")
    precedes = Or(recent > earlier, And(recent == earlier, start1 < start2))
    check("strictly newer sessions precede every older transcript hit",
          [recent > earlier], precedes)
    check("equal session times require merging hits across sessions",
          [recent == earlier, start1 != start2], precedes, witness=True)


def lifecycle():
    # Commands are serialized by the recording mutex. At a command boundary
    # the persisted mode and the microphone gate must agree, including on error.
    gate, persisted, pause, written = Bools("paused persisted request_paused db_committed")
    committed = If(written, pause, persisted)
    check("failed pause can silently disable capture",
          [gate == persisted, Not(gate), pause, Not(written)], pause == committed, witness=True)
    check("failed resume can silently enable capture",
          [gate == persisted, gate, Not(pause), Not(written)], pause == committed, witness=True)
    after = If(written, pause, gate)
    check("only committed commands change the microphone mode", [gate == persisted],
          And(after == committed, Implies(Not(written), after == gate)))

    # Count successful thread creations and joins. A finished receiver may
    # close the sender before join; it still occupies the sole worker slot.
    spawned, joined, action = Ints("workers_created workers_joined operation")
    live, = Bools("has_thread")
    valid = [joined >= 0, spawned == joined + If(live, 1, 0), action >= 0, action <= 2]
    start, finish = action == 1, action == 2
    launched = And(start, Not(live))
    collected = And(finish, live)
    owns = Or(launched, And(live, Not(finish)))
    count = spawned + If(launched, 1, 0) - joined - If(collected, 1, 0)
    check("worker owns exactly the unjoined thread", valid,
          And(count == If(owns, 1, 0), Implies(finish, count == 0)))
    check("a repeated start must not overwrite an unjoined handle",
          valid + [start, live], spawned + 1 - joined == 1, witness=True)


def spool():
    # Lengths are measured in items (float samples locally, bytes for cloud).
    f, t, d, c, limit, i = Ints("file tail disk_used tail_used limit index")
    valid = [0 <= d, d <= f, 0 <= c, c <= t, Or(d == f, c == 0), limit > 0]
    remaining = (f - d) + (t - c)
    size = If(remaining < limit, remaining, limit)
    on_disk = If(remaining > t, remaining - t, 0)
    disk = If(size < on_disk, size, on_disk)
    copied = size - disk
    start = t - (remaining - disk)
    check("spool take uses committed file data and valid tail bounds", valid, And(
        on_disk == f - d, 0 <= disk, d + disk <= f, 0 <= copied, c + copied <= t,
        Implies(copied > 0, And(start == c, d + disk == f))))
    check("spool reader preserves the inductive partition after every read", valid, And(
        Or(d + disk == f, c + copied == 0), remaining - size == f - (d + disk) + t - (c + copied),
        Implies(remaining > 0, And(size > 0, remaining - size < remaining))))
    # Index the output symbolically. Equality of positions is independent of
    # the sample value and covers a single read spanning the file and the tail.
    origin = If(i < disk, d + i, f + start + i - disk)
    check("FIFO for every emitted element including the disk/tail boundary",
          valid + [0 <= i, i < size], And(origin == d + c + i, 0 <= origin, origin < f + t))
    check("a large source block cannot exceed the inference cap",
          valid + [limit == 16384], size <= 16384)
    check("cloud messages never split a PCM16 sample",
          valid + [limit == 3200, remaining % 2 == 0], And(size <= 3200, size % 2 == 0))

    cap, n, current = Ints("capacity incoming current")
    pending = [cap > 0, f >= 0, 0 <= t, t <= cap, n >= 0]
    flush = n > cap - t
    file_after = f + If(flush, t, 0) + If(n > cap, n, 0)
    tail_after = If(n > cap, 0, If(flush, 0, t) + n)
    check("pending append conserves total length with bounded in-memory tail", pending,
          And(file_after + tail_after == f + t + n, 0 <= tail_after, tail_after <= cap))
    check("both spools hold at most 128 KiB of live tail data", pending + [
        Or(cap == 16384, cap == 65536), 0 <= current, current <= cap],
        If(cap == 16384, 4, 1) * (current + tail_after) <= 131072)
    check("using the physical length on failed spill can forward an uncommitted byte",
          pending + [t == cap, n == 2, f == 0], f + 1 + t == f + t, witness=True)
    check("an empty pending spool alone does not imply EOF",
          pending + [f + t == 0, current > 0], current + f + t == 0, witness=True)

    # After close no producer can append. Each successful read consumes only
    # the current spool, swapping in the pending spool when current is empty.
    waiting = f + t
    active = If(current > 0, current, waiting)
    later = If(current > 0, waiting, 0)
    for batch in (16384, 3200):
        def reads(count):
            return (count + batch - 1) / batch

        before = reads(current) + reads(waiting)
        after = reads(If(active > batch, active - batch, 0)) + reads(later)
        closed = [current >= 0, waiting >= 0]
        check(f"closed FIFO remaining reads, batch {batch}", closed,
              And((before == 0) == (current + waiting == 0),
                  Implies(before > 0, And(after == before - 1, after >= 0))))
        ideal = reads(current + waiting)
        check(f"spool boundary costs at most one extra read, batch {batch}",
              closed, And(ideal <= before, before <= ideal + 1))
        check(f"one partially filled batch per spool, batch {batch}",
              closed + [current == 2, waiting == 2], before == ideal, witness=True)


def signal():
    step, phase, emitted, rate = Ints("step phase emitted rate")
    unit = 16000
    # The loop emits the least k for which phase + k*rate exceeds one input frame.
    domain = [rate > 0, phase >= 1, phase <= rate, emitted >= 0,
              phase + emitted * rate > unit,
              Or(emitted == 0, phase + (emitted - 1) * rate <= unit)]
    after = phase + emitted * rate - unit
    initial = [rate > 0, emitted >= 0, phase == unit,
               phase + emitted * rate > unit,
               Or(emitted == 0, phase + (emitted - 1) * rate <= unit)]
    check("first callback emits the initial sample exactly once", initial, And(emitted == 1, after == rate))
    check("resampler phase induction", domain, And(after >= 1, after <= rate))
    frames, count = Ints("frames count")
    invariant = phase == count * rate - (frames - 1) * unit
    check("sample clock conservation", domain + [frames >= 1, invariant],
          after == (count + emitted) * rate - frames * unit)
    check("unique output count", [frames >= 1, rate > 0, invariant, phase > 0, phase <= rate],
          And((count - 1) * rate <= (frames - 1) * unit, (frames - 1) * unit < count * rate))
    check("old lookahead discards a single input", [frames == 1, rate == 8000],
          If(frames < 2, 0, 1) == 1 + ((frames - 1) * unit) / rate, witness=True)
    for decimation in [1, 2, 3, 6, 12]:
        skip = (step + decimation - frames % decimation) % decimation
        check(f"integer decimation by {decimation}", [step >= 0, step < decimation, frames >= 0],
              And(skip >= 0, skip < decimation, (frames + skip) % decimation == step))
    ready, limit = Ints("available limit")
    kept = If(ready > limit + 320, limit + 320, ready)
    delivered = If(kept < limit, kept, limit)
    check("reference backlog at most 20ms", [ready >= 0, limit >= 0],
          And(delivered >= 0, delivered <= limit, delivered <= ready,
              kept - delivered >= 0, kept - delivered <= 320))
    mic, render = Ints("mic render")
    mixed = If(mic + render > 32768, 32768, If(mic + render < -32768, -32768, mic + render))
    check("mixed PCM headroom", [mic >= -32768, mic <= 32767, render >= -32768, render <= 32767],
          And(mixed >= -32768, mixed <= 32768, Implies(render == 0, mixed == mic)))
    mixed_mode, explicit, switch, device = Bools("mixed explicit switch device")
    enabled = If(explicit, switch, mixed_mode)
    opened = And(Or(mixed_mode, enabled), device)
    processing = And(enabled, opened)
    audible = And(mixed_mode, opened)
    check("automatic AEC follows the available mixed source", [Not(explicit)],
          And(processing == audible, audible == And(device, mixed_mode)))
    check("AEC-only capture never doubles the system track",
          [explicit, switch, Not(mixed_mode)], And(Not(audible), processing == device))
    check("missing device falls back to unmixed, unfiltered microphone",
          [Not(device)], And(Not(processing), Not(audible)))
    check("explicit AEC off does not mute the mixed source",
          [explicit, Not(switch)], And(Not(processing), audible == And(mixed_mode, device)))
    pending, n = Ints("pending block")
    complete = (pending + n) / 160
    output = If(complete > 3, (complete - 3) * 160, 0)
    remaining = pending + n - output
    check("AEC delay and flush conservation", [pending >= 0, pending < 640, n >= 0],
          And(remaining >= 0, remaining < 640, output + remaining == pending + n))
    sent, queue, batch, processed, take = Ints("sent queued batch processed take")
    fifo = [queue >= 0, batch >= 0, processed >= 0, sent == queue + batch + processed]
    check("ASR queue to batch", fifo + [take >= 0, take <= queue],
          And(queue - take >= 0, sent == queue - take + batch + take + processed))
    check("ASR finish after drain", fifo + [queue == 0], sent == processed + batch)
    # The old 16,384 threshold decided whether to take another whole block.
    # It does not bound the number of blocks waiting in the input channel.
    n, max_chunk, budget, consumed = Ints("incoming maximum_chunk budget consumed")
    chunk = [batch >= 0, batch < 16384, n > 0, n <= max_chunk]
    check("former coalescing can exceed its threshold", chunk + [n == 160],
          batch + n <= 16384, witness=True)
    check("former coalesced batch is bounded by threshold minus one plus maximum input",
          chunk, batch + n <= 16383 + max_chunk)
    backlog = queue + n - consumed
    after = If(backlog > 0, backlog, 0)
    check("queue stays within budget if service keeps up in every interval",
          [queue >= 0, queue <= budget, n >= 0, consumed >= n], after <= budget)
    check("a persistent one-sample shortfall exceeds any fixed backlog budget",
          [budget >= 0, queue == budget, n > 0, consumed == n - 1], after > budget)
    check("one minute with a 10 percent ASR deficit can exceed a second of backlog",
          [queue == 0, n == 16000 * 60, consumed * 10 == n * 9], after <= 16000, witness=True)

    # Quantify over arbitrary ASR input batch sizes, without making claims
    # about recognition quality or the response of the managed ONNX model.
    written, delivered, delayed, block, produced = Ints("written delivered delayed block_size produced")
    buffering = [written == delivered + delayed, delivered >= 0, delayed >= 0,
                 block >= 0, produced >= 0, produced <= delayed + block]
    unconsumed = delayed + block - produced
    check("filter switch drains exactly the outstanding samples", buffering, And(
        unconsumed >= 0, delivered + produced + unconsumed == written + block))
    check("dropping a filter without a flush loses its pending audio", buffering + [delayed > 0],
          delivered == written, witness=True)
    # Refill is single-producer. The callback can only consume frames
    # between measuring the queue and publishing a decoded batch.
    capacity, held, drained, packet, bound = Ints("capacity held consumed packet maximum_packet")
    queue = [capacity > 0, 0 <= held, held <= capacity, 0 <= drained, drained <= held,
             0 <= packet, packet <= bound]
    check("last decoded packet bounds queue overshoot", queue,
          And(0 <= held - drained + packet, held - drained + packet <= capacity + bound))
    cursor, step_size = Reals("cursor frame_step")
    frames, consumed = Ints("available_frames discarded_frames")
    # Removing the integer part of a cursor leaves the same sample coordinate
    # even if fast playback advances past the last frame in the current buffer.
    check("playback retains fractional position across buffer drains",
          [cursor >= 0, step_size > 0, frames > 0, 0 <= consumed, consumed <= frames,
           consumed <= cursor + step_size, Or(consumed == frames, cursor + step_size < consumed + 1)],
          And(cursor + step_size - consumed >= 0,
              Implies(consumed < frames, cursor + step_size - consumed < 1),
              consumed + (cursor + step_size - consumed) == cursor + step_size))

    ts, target, size = Ints("packet_start target packet_size")
    skip = If(target > ts, target - ts, 0)
    check("packet trimming", [target >= 0, ts >= 0, size > 0],
          And(Implies(skip >= size, ts + size <= target),
              Implies(skip < size, And(ts + skip >= target, Implies(ts <= target, ts + skip == target)))))
    check("old one-packet trim can resume early", [ts == 0, size == 4096, target == 5000],
          ts + size >= target, witness=True)


def timing():
    rate, samples, ms = Ints("rate sample_count seek_ms")
    u64, i64 = 2**64-1, 2**63-1
    check("the former sample clock wraps at the first u64 product overflow",
          [samples == u64 // 1000 + 1],
          ((samples * 1000) % (u64 + 1)) / 16000 == samples / 16, witness=True)
    check("premature saturation changes a representable seek position",
          [ms == u64 // 16000 + 1], ms * 16 == u64 // 1000, witness=True)
    check("16 kHz divisions share the exact same floor",
          [samples >= 0, samples <= u64],
          And(samples * 1000 / 16000 == samples / 16, samples / 16 <= i64))
    check("intermediate duration and seek products fit u128",
          [0 <= rate, rate < 2**32, 0 <= samples, samples <= u64, 0 <= ms, ms <= i64],
          And(samples * 1000 < 2**128, ms * rate < 2**128))
    n, bins, a, b, r1, r2 = Ints("frames bins lo hi r1 r2")
    # i is a one-based boundary. Demonstrate that the exact u128
    # numerator and the usize quotient are representable before narrowing.
    i = Ints("boundary")[0]
    check("long bar product and downcast preserve the mathematical quotient", [
        1 <= i, i <= bins, bins <= n, n <= u64,
        b >= 0, 0 <= r2, r2 < bins, bins * b + r2 == i * n,
    ], And(i * n < 2**128, i <= b, b <= n))
    # Consecutive floor divisions have numerators x and x+n.
    check("successive nonempty waveform bins", [
        n >= bins, bins > 0, a >= 0, b >= 0, 0 <= r1, r1 < bins, 0 <= r2, r2 < bins,
        bins * a + r1 + n == bins * b + r2,
    ], b > a)
    check("last bin reaches EOF", [n >= bins, bins > 0, 0 <= r2, r2 < bins, b * bins + r2 == n * bins], b == n)
    check("old waveform omitted the last peak", [n == 137, bins == 136], (n / bins) * bins == n, witness=True)
    duration, at, wanted, left, shortest = Ints("duration at wanted left shortest")
    # Base at=0 and shortest=min(50, duration/count). The loop carries the
    # previous endpoint as its exact next start and reserves all later minima.
    count, = Ints("sentences")
    minimum = If(duration / count < 50, duration / count, 50)
    check("sentence initial capacity", [duration >= 0, count > 0],
          And(minimum >= 0, minimum <= 50, count * minimum <= duration))
    domain = [duration >= 0, shortest >= 0, at >= 0, left >= 0, at + (left+1)*shortest <= duration]
    lo = at + shortest
    hi = duration - left*shortest
    end = If(wanted < lo, lo, If(wanted > hi, hi, wanted))
    check("sentence clipping induction", domain,
          And(lo <= hi, end >= at + shortest, end + left*shortest <= duration))
    check("last sentence ends at recording boundary", domain + [left == 0, wanted == duration], end == duration)
    check("old minimum creates overlapping rows", [duration == 100, count == 3],
          50 <= (duration + count / 2) / count, witness=True)


    # The streaming encoder stores the peak of each full frame. The two
    # audio/preview.rs splits every nonempty bin into a left edge, aligned
    # whole blocks, and a right edge. The middle can be empty.
    pos, end, k = Ints("pos end sample")
    stride = 1024
    first, last = (pos + stride - 1) / stride, end / stride
    split = If(end < first * stride, end, first * stride)
    tail = If(split > last * stride, split, last * stride)
    whole_start = If(first <= last, first, last)
    limits = [pos >= 0, pos < end, end <= n]
    check("cached range never exceeds the stored blocks", limits,
          And(whole_start >= 0, whole_start <= last, last <= (n + stride - 1) / stride))
    check("partial ranges each fit one block", limits, And(
        pos <= split, split <= tail, tail <= end,
        Implies(pos < split, pos / stride == (split - 1) / stride),
        Implies(tail < end, tail / stride == (end - 1) / stride)))
    left = And(k >= pos, k < split)
    middle = And(k / stride >= whole_start, k / stride < last)
    right = And(k >= tail, k < end)
    hits = If(left, 1, 0) + If(middle, 1, 0) + If(right, 1, 0)
    check("each sample contributes to exactly its own bin", limits + [k >= 0],
          hits == If(And(k >= pos, k < end), 1, 0))
    block, partial, found = Ints("block_peak edge_peak previous_peak")
    take = If(found >= partial, found, partial)
    check("skipping a dominated edge preserves the exact maximum",
          [partial >= 0, partial <= block, found >= 0],
          If(block > found, take, found) == take)
    check("borrowing a full block peak for its edge can overstate the waveform",
          [partial >= 0, partial < block, found >= 0], If(block > found, block, found) == take,
          witness=True)

    header = 326
    length, samples = Ints("part_bytes samples")
    remaining = If(length >= header, length - header, 0)
    count = remaining / 2
    check("WAV recovery drops at most a trailing half sample", [length >= header], And(
        count >= 0, header + 2 * count <= length, length < header + 2 * count + 2))
    riff = header - 8 + 2 * samples
    check("WAV publish is idempotent after a failed rename",
          [samples > 0, riff < 2**32, length == riff + 8], And(
              count == samples, length == header + 2 * count, 2 * count < 2**32))
    check("a 32-bit PCM size alone cannot guarantee a representable RIFF file",
          [samples > 0, 2 * samples < 2**32], riff < 2**32, witness=True)
    meta, other_meta, file, replacement = Ints("size_mtime other_size_mtime file_id replacement")
    check("size and mtime cannot identify a replaced recording",
          [meta == other_meta, file >= 0, replacement >= 0], file == replacement, witness=True)
    stored = If(samples == 0, 1, samples)
    check("nonempty 16 kHz container preserves captured milliseconds",
          [samples >= 0], And(stored > 0, stored / 16 == samples / 16))
    check("1024 silent frames can inflate a zero-length recording",
          [samples >= 0], If(samples == 0, 1024, samples) / 16 == samples / 16, witness=True)
    old_len, new_len, published = Ints("progress_ms sealed_ms header_frames")
    check("published header can outlive stale progress",
          [old_len >= 0, new_len == published / 16, published > 0,
           new_len >= old_len, new_len < old_len + 2000], old_len == new_len, witness=True)

    srt, finish = Ints("start_ms end_ms")
    cap = (1 << 63) - 1
    valid = [srt >= 0, finish >= srt, finish <= cap]
    minimum = If(srt > cap - 500, cap, srt + 500)
    displayed = If(finish >= minimum, finish, minimum)
    check("SRT minimum duration respects signed range", valid, And(
        displayed >= finish, displayed <= cap, Or(displayed - srt >= 500, displayed == cap)))
    check("old SRT arithmetic can overflow", valid, srt + 500 <= cap, witness=True)


def interface():
    # Induction for a fixed utterance within one recording. A final seals
    # its ID even if its interim has not arrived on the other subscription.
    closed = Array("sealed", IntSort(), BoolSort())
    target, event, active_id = Ints("target incoming displayed")
    final, current_session = Bools("is_final current_recording")
    domain = [target > 0, event > 0, active_id >= 0,
              Or(active_id == 0, Not(Select(closed, active_id)))]
    keep = Or(Not(current_session), And(Not(final), Select(closed, event)))
    next_id = If(keep, active_id, If(final, If(active_id == event, 0, active_id), event))
    after = If(And(current_session, final), Store(closed, event, True), closed)
    check("a sealed interim never returns to the HUD", domain,
          Implies(Select(after, target), next_id != target))
    check("a final leaves the next distinct interim visible", domain + [
          current_session, final, active_id != event], next_id == active_id)
    check("an old recording cannot change the live transcript", domain + [
          Not(current_session)], And(after == closed, next_id == active_id))
    unguarded = If(And(current_session, Not(final)), event, active_id)
    check("a late interim can follow its final on another subscription",
          domain + [current_session, Not(final), Select(closed, target)],
          unguarded != target, witness=True)

    # A list read may be older than a final event or include it already.
    db, visible, notices = Ints("stored_rows listed_rows distinct_notices")
    domain = [0 <= visible, visible <= db, 0 <= notices, notices <= db]
    merged = If(visible > notices, visible, notices)
    check("either snapshot or complete notifications can establish a live count",
          domain, And(visible <= merged, notices <= merged, merged <= db,
                      Implies(Or(db == visible, db == notices), merged == db)))
    check("incrementing the snapshot on notification can count an insert twice",
          [visible == db, db == 1], visible + 1 == db, witness=True)
    check("blindly installing a stale snapshot can undo a final event",
          [db == notices, db == 1, visible == 0], visible == db, witness=True)
    op, starts, seeks = Ints("op started gestures_committed")
    active, same = Bools("dragging same_session")
    # down=0, move=1, up=2, leave=3. A repeated down updates the same gesture.
    domain = [op >= 0, op <= 3, starts >= 0, seeks >= 0, starts == seeks + If(active, 1, 0)]
    finish = Or(op == 2, op == 3)
    next_active = Or(op == 0, And(active, op == 1))
    next_seeks = seeks + If(And(active, finish), 1, 0)
    next_starts = starts + If(And(Not(active), op == 0), 1, 0)
    check("at most one seek per scrub by induction", domain,
          And(next_starts == next_seeks + If(next_active, 1, 0), next_seeks >= seeks))
    check("release and exit cannot both commit", domain + [active, finish],
          And(next_seeks == starts, Not(next_active)))
    old, event = Bools("previous_playing event_playing")
    old_ms, event_ms = Ints("old_position event_position")
    issued, expected = Ints("event_request playback_request")
    older = [issued > 0, issued < expected, expected < 2**53, same, Not(active)]
    check("a session match alone does not prevent a late seek",
          older + [old_ms >= 0, event_ms >= 0],
          If(And(Not(active), same), event_ms, old_ms) == old_ms, witness=True)
    accept = And(Not(active), same, issued == expected)
    unchanged = And(If(accept, event, old) == old, If(accept, event_ms, old_ms) == old_ms)
    check("same-session late seek cannot alter cursor or playing state", older, unchanged)
    check("drag blocks both progress fields", [active], unchanged)
    check("old progress crosses sessions", [Not(same), Not(active)], event == old, witness=True)
    check("other session cannot change playback", [Not(same)], unchanged)
    previous, ms = Ints("previous_second elapsed_ms")
    after = If(ms / 1000 > previous, ms / 1000, previous)
    check("whole-second monotonic clock", [previous >= 0, ms >= 0],
          And(after >= previous, Implies(ms < (previous + 1) * 1000, after == previous)))
    sent, current = Ints("request latest")
    result, incoming, newer = Ints("displayed response newer")
    apply = lambda generation, data, old: If(generation == current, data, old)
    check("superseded results are independent of response order", [sent < current], And(
        apply(sent, incoming, apply(current, newer, result)) == newer,
        apply(current, newer, apply(sent, incoming, result)) == newer,
        apply(sent, incoming, result) == result))
    prior, level = Reals("previous_level raw")
    scaled = If(level >= prior, (35*prior + 65*level)/100, (78*prior + 22*level)/100)
    filtered = If(scaled < 8/1000, 0, scaled)
    check("attack and release preserve normalized volume",
          [prior >= 0, prior <= 1, level >= 0, level <= 1],
          And(filtered >= 0, filtered <= 1, Implies(level < prior, filtered <= prior)))
    now, last, delay = Ints("now last delay")
    wait = If(now - last < 160, 160 - (now - last), 0)
    check("meter updates at least 160ms apart for an active stream",
          [now >= last, delay >= wait], now + delay >= last + 160)
    budget, interim, used, take = Ints("limit partial used take")
    # A separator is charged only when another non-empty piece is added.
    space = budget - used - If(used > 0, 1, 0)
    check("caption budget accounts for separators",
          [budget == 1200, interim >= 0, interim <= used, used <= budget, space > 0, take > 0, take <= space],
          used + If(used > 0, 1, 0) + take <= 1200)
    override, plugin = Bools("override plugin")
    user, builtin, separate = Ints("user builtin separate")
    value = If(override, user, If(plugin, separate, builtin))
    check("settings precedence and isolation", [], And(
        Implies(override, value == user), Implies(And(plugin, Not(override)), value == separate),
        Implies(And(Not(plugin), Not(override)), value == builtin)))
    # Lower-bound search maintains the first crossing in [lo, hi].
    size, crossing, lo, hi = Ints("size crossing lo hi")
    mid = lo + (hi - lo) / 2
    domain = [0 <= lo, lo <= crossing, crossing <= hi, hi <= size, size < 2**32, lo < hi]
    low, high = If(mid < crossing, mid + 1, lo), If(mid < crossing, hi, mid)
    check("binary search endpoints cannot wrap the unsigned JS midpoint", domain,
          And(0 <= hi - lo, hi - lo < 2**32, lo <= mid, mid < hi))
    check("adding indices before a JS unsigned shift can move backward",
          domain + [lo == 2**31, hi == lo + 1], ((lo + hi) % 2**32) / 2 >= lo, witness=True)
    check("timeline search keeps the crossing and strictly shrinks", domain,
          And(lo <= low, low <= crossing, crossing <= high, high <= hi, high - low < hi - lo))
    check("press cancellation can commit a false origin before pointer release",
          [active, op == 2, old_ms > 0, event_ms == 0], event_ms == old_ms, witness=True)

    # The first prefix maximum reaching t is a candidate. Every earlier
    # endpoint is below t. If the candidate starts too late, so do all later ones.
    t, prefix, start, finish_ms, later = Ints("t prefix start finish later")
    maximum = If(prefix > finish_ms, prefix, finish_ms)
    check("interval index returns the earliest match", [prefix < t, maximum >= t, later >= start],
          And(finish_ms >= t, Implies(start > t, later > t)))


def mixer():
    zmin = lambda a, b: If(a <= b, a, b)
    zmax = lambda a, b: If(a >= b, a, b)
    clamp = lambda v, lo, hi: zmax(lo, zmin(hi, v))

    limit = RealVal(94) / 100
    peak, prev_peak, gain, t, s = Reals("peak prev_peak gain t s")
    prev_ceiling = If(prev_peak > limit, limit / prev_peak, RealVal(1))
    ceiling = If(peak > limit, limit / peak, RealVal(1))
    recovered = gain + (1 - gain) / 75
    end = zmin(recovered, zmin(prev_ceiling, ceiling))
    valid_limiter = [peak >= 0, prev_peak >= 0, gain > 0, gain <= prev_ceiling, prev_ceiling <= 1]
    check("limiter end gain keeps both buffered and incoming ceilings", valid_limiter,
          And(end > 0, end <= prev_ceiling, end <= ceiling, end <= 1))
    ramp_gain = gain + (end - gain) * t
    check("limiter lookahead ramp bounds the buffered block",
          valid_limiter + [t >= 0, t <= 1, s >= -prev_peak, s <= prev_peak],
          And(-limit <= s * ramp_gain, s * ramp_gain <= limit))
    check("without lookahead a step peak exceeds the limiter ceiling",
          valid_limiter + [peak > limit, gain > ceiling],
          peak * gain <= limit, witness=True)

    # 10 ms mixer frames (160) plus 2 ms limiter lookahead (32): strictly < 192 buffered.
    in_prev, used, lim_len, k = Ints("in_prev used lim_len k")
    frames = (used + k) / 160
    next_used = (used + k) % 160
    emitted_now = If(frames > 0, If(lim_len == 0, frames * 160 - 32, frames * 160), 0)
    next_lim = If(frames > 0, 32, lim_len)
    emitted_prev = in_prev - used - lim_len
    check("mixer preserves sample count and bounds buffering below 192",
          [in_prev >= 0, used >= 0, used < 160, lim_len >= 0, lim_len <= 32,
           used + lim_len <= in_prev, k >= 0, Or(lim_len == 0, lim_len == 32)],
          And(next_used + next_lim < 192,
              emitted_prev + emitted_now + next_used + next_lim == in_prev + k))

    max_gain, desired = Reals("max_gain desired")
    rate = If(desired < gain, RealVal(12) / 100, RealVal(2) / 100)
    next_gain = gain + (desired - gain) * rate
    check("level target stays within [0.25, max] and moves monotonically toward desired",
          [max_gain >= RealVal(1) / 4, gain >= RealVal(1) / 4, gain <= max_gain,
           desired >= RealVal(1) / 4, desired <= max_gain],
          And(next_gain >= RealVal(1) / 4, next_gain <= max_gain,
              Implies(desired < gain, And(desired <= next_gain, next_gain <= gain)),
              Implies(desired >= gain, And(gain <= next_gain, next_gain <= desired))))
    _ = clamp


def sensevoice():
    zmin = lambda a, b: If(a <= b, a, b)
    zmax = lambda a, b: If(a >= b, a, b)
    clamp = lambda v, lo, hi: zmax(lo, zmin(hi, v))

    p1, p2 = Ints("p1 p2")
    rev1, rev2 = clamp(p1 / 8, 4800, 9600), clamp(p2 / 8, 4800, 9600)
    check("revision interval is bounded in [4800, 9600] and monotonic",
          [p1 >= 0, p2 >= p1],
          And(4800 <= rev1, rev1 <= 9600, rev1 <= rev2))

    buf_start, seg_start, committed = Ints("buf_start seg_start committed")
    onset = seg_start - buf_start
    cap = If(seg_start > committed, seg_start - committed, 0)
    lead = zmin(onset, cap)
    check("onset lead respects committed watermark and pre-roll bounds",
          [0 <= buf_start, buf_start <= seg_start, committed >= 0],
          And(0 <= lead, lead <= onset,
              Implies(seg_start >= committed, seg_start - lead >= committed),
              Implies(seg_start < committed, lead == 0)))
    check("uncapped onset restoration can cross committed watermark",
          [0 <= buf_start, buf_start <= seg_start, committed >= 0, seg_start >= committed],
          seg_start - onset >= committed, witness=True)

    window_len, context, overlap, forced = Ints("window_len context overlap forced")
    has_forced = Bool("has_forced")
    check("former forced cut <= overlap stalls bounded decode",
          [window_len > overlap, overlap >= 0, 0 <= forced, forced <= overlap],
          forced - zmin(overlap, forced) >= 1, witness=True)
    min_cut = zmax(context, overlap) + 1
    cut = If(And(has_forced, forced >= min_cut, forced <= window_len), forced, window_len)
    next_ctx = zmin(overlap, cut)
    advance = cut - next_ctx
    check("bounded cut step strictly advances decode window",
          [window_len >= 2, 0 <= context, context < window_len, 0 <= overlap, overlap < window_len],
          And(cut > context, cut <= window_len, next_ctx <= overlap, advance >= 1))


if __name__ == "__main__":
    archive()
    lifecycle()
    spool()
    signal()
    timing()
    interface()
    mixer()
    sensevoice()
    print(f"{proved} negations unsatisfiable, {examples} counterexamples to weaker or former rules")
