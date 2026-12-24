import { dropBase, dropRecord, putRecord } from "./scopeKeys.ts";
import { markApplied } from "./applied.ts";
import { own, putOwn, see, type LogFile, type ScopeOptions, type ScopeState, type Transport } from "./scopeState.ts";
import { parseSyncFile } from "./syncFile.ts";

const settling = new WeakMap<ScopeState, (() => void)[]>();

export function settleWhenDurable(state: ScopeState, settle: () => void) {
  const queue = settling.get(state);
  if (queue) queue.push(settle);
  else settling.set(state, [settle]);
}

export function settleDurable(state: ScopeState) {
  const queue = settling.get(state);
  if (!queue) return;
  settling.delete(state);
  for (const settle of queue) settle();
}

function appendOutgoing(state: ScopeState, device: string, now: number, ops: LogFile["ops"], updateOrigins: boolean) {
  const seq = ++state.seq;
  if (updateOrigins) {
    for (const op of ops) {
      const record = own(state.records, op.k);
      if (record?.h === op.h) putRecord(state, op.k, { ...record, o: [device, seq] });
    }
  }
  (state.journal ??= []).push({ v: 1, kind: "log", device, seq, at: now, ops });
}

export function utf8Size(text: string): number {
  if (!/[^\x00-\x7f]/.test(text)) return text.length;
  let bytes = 0;
  for (const char of text) {
    const code = char.codePointAt(0)!;
    if (code <= 0x7f) bytes += 1;
    else if (code <= 0x7ff) bytes += 2;
    else bytes += char.length === 2 ? 4 : 3;
  }
  return bytes;
}

export function discardUnsent(state: ScopeState, ops: LogFile["ops"]) {
  for (const op of ops) {
    if (own(state.records, op.k)?.h !== op.h) continue;
    dropRecord(state, op.k);
    dropBase(state, op.k);
  }
}

function queueOutgoing(state: ScopeState, device: string, now: number, options: ScopeOptions) {
  const { maxPayloadBytes, writeDeadline } = options;
  if (writeDeadline) {
    const expired = new Set(state.outbox.filter((op) => (writeDeadline(op.k, op.v) ?? Infinity) <= now));
    discardUnsent(state, [...expired]);
    state.outbox = state.outbox.filter((op) => !expired.has(op));
  }
  if (!state.outbox.length) return 0;
  if (maxPayloadBytes === undefined) {
    appendOutgoing(state, device, now, state.outbox, false);
    state.outbox = [];
    return 0;
  }
  const budget = maxPayloadBytes - 1024;
  const sizes = state.outbox.map((op) => utf8Size(JSON.stringify(op)) + 1);
  let ops: LogFile["ops"] = [];
  let bytes = 0;
  let skipped = 0;
  for (const [index, op] of state.outbox.entries()) {
    const size = sizes[index]!;
    if (size > budget) {
      if (own(state.records, op.k)?.h === op.h) {
        putOwn((state.skippedOversized ??= Object.create(null)), op.k, op.h);
        skipped++;
      }
      continue;
    }
    if (bytes + size > budget) {
      appendOutgoing(state, device, now, ops, true);
      ops = [];
      bytes = 0;
    }
    ops.push(op);
    bytes += size;
  }
  if (ops.length) appendOutgoing(state, device, now, ops, true);
  state.outbox = [];
  return skipped;
}

type OutgoingMatch = { logId?: string };

function outgoingLookup(state: ScopeState, transport: Transport, scope: string, removed = false) {
  const logs = new Map<string, string>();
  const logKey = (device: string, seq: number) => `${device}\n${seq}`;
  const snapshots = new Map<string, number>();
  const inspected = new Set(state.recoveryInspected);
  const known = new Set(inspected);
  let read = false;
  let pending = false;
  const indexSnapshot = (vector: Record<string, number>) => {
    for (const [device, seq] of Object.entries(vector)) {
      if (seq > (snapshots.get(device) ?? 0)) snapshots.set(device, seq);
    }
  };
  for (const [id, entry] of Object.entries(state.files)) {
    if (entry.k === "bad") continue;
    known.add(id);
    if (entry.k === "log" && entry.s !== undefined) logs.set(logKey(entry.d, entry.s), id);
    if (entry.k === "snapshot" && entry.vv) indexSnapshot(entry.vv);
  }
  const match = (file: LogFile): OutgoingMatch | undefined => {
    const logId = logs.get(logKey(file.device, file.seq));
    if (logId !== undefined) return { logId };
    return (snapshots.get(file.device) ?? 0) >= file.seq ? {} : undefined;
  };
  return async (file: LogFile): Promise<OutgoingMatch | null | undefined> => {
    const cached = match(file);
    if (cached) return cached;
    if (!read) {
      read = true;
      try {
        const listing = await transport.read(scope, [...known], "recovery");
        const present = new Set(listing.present);
        for (const id of inspected) if (!present.has(id)) inspected.delete(id);
        const unreadable = new Set([...listing.pending, ...listing.damaged.map(({ id }) => id)]);
        pending = unreadable.size > 0;
        for (const { id, payload } of listing.files) {
          const entry = parseSyncFile(payload);
          if (!entry) {
            pending = true;
            continue;
          }
          if (entry.kind === "log") logs.set(logKey(entry.device, entry.seq), id);
          else indexSnapshot(entry.vv);
          if (present.has(id) && !unreadable.has(id) && !state.journal?.some((batch) =>
            entry.kind === "log"
              ? entry.device === batch.device && entry.seq === batch.seq
              : (own(entry.vv, batch.device) ?? 0) >= batch.seq
          )) inspected.add(id);
        }
        if (inspected.size) state.recoveryInspected = [...inspected];
        else delete state.recoveryInspected;
      } catch (error) {
        if (!(error instanceof Error) || error.name === "AbortError" || (!removed && error.name !== "TimeoutError")) throw error;
        pending = true;
      }
    }
    return match(file) ?? (pending ? null : undefined);
  };
}

function finishOutgoing(state: ScopeState, file: LogFile, { logId }: OutgoingMatch, bytes: number, now: number) {
  if (logId !== undefined) {
    state.files[logId] = { d: file.device, k: "log", s: file.seq, at: file.at, b: bytes };
  }
  markApplied(state, file.device, file.seq);
  see(state, file.device, now);
}

export async function recoverRemovedOutgoing(state: ScopeState, transport: Transport, scope: string, now: number, discard: (key: string) => boolean, discardAbsent: boolean, onOutgoingRecovery: (file: LogFile) => void) {
  const remaining: LogFile[] = [];
  const absent: LogFile["ops"] = [];
  const landed: { file: LogFile; match: OutgoingMatch }[] = [];
  const findOutgoing = outgoingLookup(state, transport, scope, true);
  for (const file of state.journal ?? []) {
    const dropped = file.ops.filter((op) => discard(op.k));
    if (!dropped.length) {
      remaining.push(file);
      continue;
    }
    const match = await findOutgoing(file);
    if (match === null || (match === undefined && !discardAbsent)) {
      remaining.push(file);
    } else if (match === undefined) {
      absent.push(...dropped);
      const ops = file.ops.filter((op) => !discard(op.k));
      if (ops.length) remaining.push({ ...file, ops });
    } else landed.push({ file, match });
  }
  if (!absent.length && !landed.length) return false;
  discardUnsent(state, absent);
  for (const { file, match } of landed) {
    finishOutgoing(state, file, match, JSON.stringify(file).length, now);
    onOutgoingRecovery(file);
  }
  if (remaining.length) state.journal = remaining;
  else {
    delete state.journal;
    delete state.recoveryInspected;
  }
  return true;
}

export async function flush(state: ScopeState, transport: Transport, scope: string, device: string, time: number | (() => number), options: ScopeOptions = {}) {
  const now = typeof time === "number" ? () => time : time;
  const previousSeq = state.seq;
  const skipped = queueOutgoing(state, device, now(), options);
  if (skipped) options.countOversized?.(skipped);
  if (!state.journal?.length) return;
  if (options.persist) {
    await options.persist(state.journal);
    settleDurable(state);
  }
  const { writeDeadline, onOutgoingRecovery } = options;
  let findOutgoing: ReturnType<typeof outgoingLookup> | undefined = undefined;
  for (let index = 0; index < state.journal.length;) {
    let file = state.journal[index]!;
    let payload = JSON.stringify(file);
    let match: OutgoingMatch | null = null;
    let checkedCarrier = file.seq > previousSeq;
    let rejectedAt = -Infinity;
    while (match === null) {
      const at = Math.max(now(), rejectedAt);
      const expired = new Set<LogFile["ops"][number]>();
      let notAfter = Infinity;
      if (writeDeadline) {
        for (const op of file.ops) {
          const deadline = writeDeadline(op.k, op.v);
          if (deadline === undefined) continue;
          if (deadline <= at) expired.add(op);
          else if (deadline < notAfter) notAfter = deadline;
        }
      }
      if (expired.size) {
        if (!checkedCarrier) {
          const landed = await (findOutgoing ??= outgoingLookup(state, transport, scope))(file);
          if (landed === null) break;
          match = landed ?? null;
          if (landed) onOutgoingRecovery?.(file);
          checkedCarrier = true;
          continue;
        }
        file = { ...file, ops: file.ops.filter((op) => !expired.has(op)) };
        state.journal[index] = file;
        discardUnsent(state, [...expired]);
        await options.persist?.(state.journal);
        payload = JSON.stringify(file);
        continue;
      }
      const id = await transport.write(scope, payload, Number.isFinite(notAfter) ? notAfter : undefined);
      if (id !== null) {
        match = { logId: id };
      } else {
        if (!Number.isFinite(notAfter)) throw new Error("[sync] carrier write returned no file ID");
        rejectedAt = notAfter;
      }
    }
    if (match === null) {
      index++;
      continue;
    }
    finishOutgoing(state, file, match, payload.length, now());
    state.journal.splice(index, 1);
    if (state.journal.length) options.checkpointOutgoing?.();
  }
  if (state.journal.length) return;
  delete state.journal;
  delete state.recoveryInspected;
  settleDurable(state);
}
