"""Exhaust bounded schedules of recording, playback, ASR and transcript refreshes.

Each operation named in a program is atomic. Locks serialize just the operations
between acquire and release. A join includes successful device shutdown.
"""
from dataclasses import dataclass, replace


def explore(programs, initial, transition, invariant, *, expect_counterexample=False):
    visited = set()
    trace = []
    failure = None
    terminal = 0

    def visit(state, lock, pc):
        nonlocal failure, terminal
        key = (state, lock, pc)
        if key in visited:
            return
        visited.add(key)
        done = all(at == len(p) for at, p in zip(pc, programs))
        if not invariant(state, done) and failure is None and (done or not expect_counterexample):
            failure = " → ".join(trace)
        if done:
            assert lock is None
            terminal += 1
            return
        enabled = 0
        for actor, at in enumerate(pc):
            if at == len(programs[actor]):
                continue
            op = programs[actor][at]
            owner = lock
            after = state
            if op == "acquire":
                if lock is not None:
                    continue
                owner = actor
            elif op == "release":
                assert lock == actor
                owner = None
            else:
                after = transition(state, actor, op)
                if after is None:  # blocked read or join
                    continue
            enabled += 1
            trace.append(f"{actor}.{op}")
            visit(after, owner, pc[:actor] + (at + 1,) + pc[actor + 1:])
            trace.pop()
        if not enabled:
            raise AssertionError(f"deadlocked schedule: {trace}")

    visit(initial, None, (0,) * len(programs))
    if not terminal or bool(failure) != expect_counterexample:
        raise AssertionError(f"unexpected result for {type(initial).__name__}: {failure}")
    print(f"{type(initial).__name__}: {len(visited)} states, {terminal} terminal states, "
          f"{'counterexample ' + failure if failure else 'no violation'}")


@dataclass(frozen=True)
class Player:
    slot: int | None = None
    live: frozenset = frozenset()


def player_step(state, actor, op):
    if op == "join":
        return Player(None, state.live - {state.slot})
    if op == "spawn":
        return replace(state, live=state.live | {actor})
    if op == "publish":
        return replace(state, slot=actor)
    raise ValueError(op)


def single_output(state, done):
    expected = set() if state.slot is None else {state.slot}
    return len(state.live) <= 1 and (not done or state.live == expected)


@dataclass(frozen=True)
class Recorder:
    active: bool = True
    row: bool = True
    file: bool = False
    finalized: bool = False
    draining: bool = False
    tail_stored: bool = False
    delete_allowed: bool = False
    removed: bool = False


def recording_step(state, actor, op):
    if op == "take":
        return replace(state, active=False)
    if op == "publish":
        return replace(state, file=True)
    if op == "finalize":
        return replace(state, finalized=state.row)
    if op == "protect":
        return replace(state, draining=True)
    if op == "last-words":
        return replace(state, tail_stored=state.row)
    if op == "unprotect":
        return replace(state, draining=False)
    if op == "panic":
        return state
    if op == "panic-guarded":
        return replace(state, draining=False)
    if op == "check":
        return replace(state, delete_allowed=not state.active and not state.draining)
    if op == "delete-row":
        if state.delete_allowed:
            return replace(state, row=False, removed=True)
        return state
    if op == "unlink":
        return replace(state, file=False) if state.removed else state
    raise ValueError((actor, op))


def protected_session(state, done):
    # A delete may temporarily leave a file while unlink is still pending.
    # A successful delete can only follow finalization of this active recording.
    return ((not state.removed or state.finalized)
            and (not done or (state.finalized and state.file == state.row)))


@dataclass(frozen=True)
class DualRecorder:
    active: int | None = 0
    draining: frozenset = frozenset()
    rows: frozenset = frozenset([0])
    files: frozenset = frozenset()
    finalized: frozenset = frozenset()
    tail_stored: frozenset = frozenset()
    delete_ok: bool = False
    removed: bool = False


def dual_step(state, actor, op):
    if op == "take0":
        return replace(state, active=None)
    if op == "protect0":
        return replace(state, draining=state.draining | {0})
    if op == "publish0":
        return replace(state, files=state.files | {0})
    if op == "finalize0":
        return replace(state, finalized=state.finalized | ({0} if 0 in state.rows else set()))
    if op == "last-words0":
        return replace(state, tail_stored=state.tail_stored | ({0} if 0 in state.rows else set()))
    if op == "unprotect0":
        return replace(state, draining=state.draining - {0})
    if op == "wait-free":
        return None if state.active is not None else state
    if op == "start1":
        return replace(state, active=1, rows=state.rows | {1})
    if op == "check0":
        return replace(state, delete_ok=(state.active != 0) and (0 not in state.draining))
    if op == "delete-row0":
        if state.delete_ok:
            return replace(state, rows=state.rows - {0}, removed=True)
        return state
    if op == "unlink0":
        return replace(state, files=state.files - {0}) if state.removed else state
    raise ValueError((actor, op))


def dual_protects_tail(state, done):
    return ((not state.removed or (0 in state.finalized and 0 in state.tail_stored))
            and (state.active != 1 or 1 in state.rows)
            and (not done or (0 in state.finalized and 0 in state.tail_stored
                              and not state.draining
                              and (0 in state.files) == (0 in state.rows)
                              and state.active == 1)))


@dataclass(frozen=True)
class Transcript:
    stored: tuple = ()
    snapshot: tuple = ()
    visible: tuple = ()
    notified: int = 0


def transcript_step(state, actor, op):
    if op == "insert":
        return replace(state, stored=state.stored + (len(state.stored) + 1,))
    if op == "read":
        return replace(state, snapshot=state.stored)
    if op in {"append", "deduplicate"}:
        row = state.stored[state.notified]
        rows = state.visible
        if op == "append" or row not in rows:
            rows += (row,)
        return replace(state, visible=rows, notified=state.notified + 1)
    if op == "replace":
        return replace(state, visible=state.snapshot)
    if op == "merge":
        arrivals = tuple(row for row in state.visible if row not in state.snapshot)
        return replace(state, visible=state.snapshot + arrivals)
    raise ValueError((actor, op))


def visible_once(state, done):
    rows = state.visible
    return (rows == state.stored[:len(rows)] and len(rows) >= state.notified
            and (not done or rows == state.stored))


@dataclass(frozen=True)
class Edit:
    # The row is already committed. Its final event is in flight when the
    # UI opens the session with an empty list. None means absent.
    db: bool | None = False
    snapshot: bool | None = None
    visible: bool | None = None
    deleted: bool = False
    marked: bool = False
    mark_succeeded: bool = False


def edit_step(state, actor, op):
    if op == "read":
        return replace(state, snapshot=state.db)
    if op == "delete":
        if state.visible is None:
            return state
        return replace(state, visible=None, db=None, deleted=True)
    if op == "mark":
        # The HUD can mark the latest row before the event arrives.
        return replace(state, db=True, mark_succeeded=True) if state.db is not None else state
    if op == "ack":
        if not state.mark_succeeded or state.deleted:
            return state
        return replace(state, marked=True, visible=True if state.visible is not None else None)
    guarded, source = op.split("-")
    if source == "event":
        value = state.visible if state.visible is not None else False
    elif source == "merge":
        value = state.snapshot if state.snapshot is not None else state.visible
    else:
        raise ValueError((actor, op))
    if guarded == "guarded":
        if state.deleted:
            value = None
        elif state.marked and value is not None:
            value = True
    return replace(state, visible=value)


def acknowledged_edits(state, done):
    return ((not state.deleted or state.visible is None)
            and (not done or state.visible == state.db))


@dataclass(frozen=True)
class Backlog:
    sent: tuple = ()
    pending: tuple = ()
    current: tuple = ()
    received: tuple = ()
    closed: bool = False
    eof: bool = False


def backlog_step(state, actor, op):
    if op == "send":
        item = (len(state.sent),)
        return replace(state, sent=state.sent + item, pending=state.pending + item)
    if op == "close":
        return replace(state, closed=True)
    if op == "join":
        return state if state.eof else None
    if state.eof:
        return state
    if op == "early-eof" and state.closed:
        return replace(state, eof=True)
    current, pending = state.current, state.pending
    if not current or (op == "swap-busy" and pending):
        current, pending = pending, current
    if not current:
        return replace(state, eof=True) if state.closed else None
    return replace(state, pending=pending, current=current[1:],
                   received=state.received + current[:1])


def drained_in_order(state, done):
    return (state.received + state.current + state.pending == state.sent
            and (not state.eof or state.closed and state.received == state.sent)
            and (not done or state.eof))


def check_interleavings():
    stop = "acquire join release".split()
    before = stop + ["spawn", "acquire", "publish", "release"]
    after = "acquire join spawn publish release".split()
    # Prior to 4b9d2b2, concurrent play calls each ran stop() before spawning.
    explore([before, before, stop], Player(), player_step, single_output, expect_counterexample=True)
    explore([after, after, stop], Player(), player_step, single_output)
    # Model replacement even when an active device exists. Same-session reuses
    # are stuttering steps with respect to live workers and slot ownership.
    explore([after, after, after, stop], Player(9, frozenset([9])), player_step, single_output)

    old_stop = "acquire take release publish finalize".split()
    old_delete = "acquire check release delete-row unlink".split()
    explore([old_stop, old_delete], Recorder(), recording_step, protected_session,
            expect_counterexample=True)
    stop = "acquire take publish finalize release".split()
    delete = "acquire check delete-row unlink release".split()
    explore([stop, delete], Recorder(), recording_step, protected_session)

    # A new capture may acquire the microphone while the old connection drains.
    # Deleting the saved session must wait until the last insert commits.
    def protects_tail(state, done):
        return (protected_session(state, done)
                and (not state.removed or state.tail_stored)
                and (not done or (state.tail_stored and not state.draining)))

    cloud = "acquire take protect release publish finalize last-words unprotect".split()
    explore([cloud, delete], Recorder(), recording_step, protects_tail)
    early = "acquire take protect release publish finalize unprotect last-words".split()
    explore([early, delete], Recorder(), recording_step, protects_tail, expect_counterexample=True)

    def draining_clears(state, done):
        return protected_session(state, done) and (not done or not state.draining)

    raw_panic = "acquire take protect release publish finalize panic".split()
    guarded_panic = "acquire take protect release publish finalize panic-guarded".split()
    explore([raw_panic, delete], Recorder(), recording_step, draining_clears,
            expect_counterexample=True)
    explore([guarded_panic, delete], Recorder(), recording_step, draining_clears)

    cloud0 = "acquire take0 protect0 release publish0 finalize0 last-words0 unprotect0".split()
    early0 = "acquire take0 protect0 release publish0 finalize0 unprotect0 last-words0".split()
    start1 = "wait-free acquire start1 release".split()
    delete0 = "acquire check0 delete-row0 unlink0 release".split()
    explore([cloud0, start1, delete0], DualRecorder(), dual_step, dual_protects_tail)
    explore([early0, start1, delete0], DualRecorder(), dual_step, dual_protects_tail,
            expect_counterexample=True)

    # One read unit per operation. A read blocks while both buffers are empty
    # and the sender is live. The extra read must observe EOF before join.
    for read in ("early-eof", "swap-busy", "read"):
        explore([["send"] * 6 + ["close", "join"], [read] * 7],
                Backlog(), backlog_step, drained_in_order,
                expect_counterexample=read != "read")

    # One writer persists in order and sends each final. Returning to the live
    # transcript starts a read. Its snapshot may arrive before or after events.
    for notify, apply in [("append", "replace"), ("deduplicate", "replace"),
                          ("append", "merge"), ("deduplicate", "merge")]:
        explore([["insert", notify] * 6, ["read", apply]], Transcript(),
                transcript_step, visible_once,
                expect_counterexample=notify == "append" or apply == "replace")


    # Force both delivery directions, then include a delayed bookmark reply.
    for guard in ("unguarded", "guarded"):
        event, merge = guard + "-event", guard + "-merge"
        for schedule in [
            [["read", event, "delete", merge]],
            [["read", merge, "delete", event]],
            [[event], ["read", merge], ["delete"], ["mark", "ack"]],
        ]:
            explore(schedule, Edit(), edit_step, acknowledged_edits,
                    expect_counterexample=guard == "unguarded")


if __name__ == "__main__":
    check_interleavings()
