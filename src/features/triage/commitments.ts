// The commitment ledger (docs/TRIAGE.md, "Commitment ledger"): promises read
// from each mailbox's mail by OpenAI, what you owe and what you wait on. The
// ledger lives in the local store; nothing here changes Outlook or sends.
// Reply and Nudge open the composer.
import { signal, untracked } from "nsh";
import { call } from "../../backend/client";
import { toast } from "../../ui";
import { openCompose } from "../compose/store";
import type { Deadline } from "./store";

export type CommitmentDirection = "owe" | "waiting";
export type CommitmentStatus = "open" | "done" | "dropped";

export interface Commitment {
  id: number;
  threadId: string;
  messageId: string;
  direction: CommitmentDirection;
  who: string;
  what: string;
  /** RFC 3339, the end of the day it is due; null when no date was given. */
  due: string | null;
  subject: string;
  sourceDate: string | null;
  status: CommitmentStatus;
  /** The conversation moved on since (you wrote, or they did): it may be done. */
  answered: boolean;
}

export interface Ledger {
  state: "idle" | "loading" | "ready" | "error";
  open: Commitment[];
  done: Commitment[];
  deadlines: Deadline[];
  reading: { configured: boolean; pending: number; error: string | null };
}

const EMPTY: Ledger = { state: "idle", open: [], done: [], deadlines: [], reading: { configured: true, pending: 0, error: null } };
const ledgers = signal<Record<string, Ledger>>({});

function patch(accountId: string, change: Partial<Ledger>) {
  const all = untracked(() => ledgers());
  ledgers.set({ ...all, [accountId]: { ...(all[accountId] ?? EMPTY), ...change } });
}

async function load(accountId: string) {
  patch(accountId, { state: "loading" });
  try {
    const answer = await call<Omit<Ledger, "state">>("triage.commitments", { accountId });
    patch(accountId, {
      state: "ready",
      open: answer.open ?? [],
      done: answer.done ?? [],
      deadlines: answer.deadlines ?? [],
      reading: answer.reading ?? EMPTY.reading,
    });
  } catch {
    patch(accountId, { state: "error" });
  }
}

export interface CommitmentSection {
  title: string;
  items: Commitment[];
}

/** One direction's open promises by when they are due: overdue, today, later, then undated. */
export function commitmentSections(open: Commitment[], direction: CommitmentDirection, now: Date): CommitmentSection[] {
  const mine = open.filter((c) => c.direction === direction);
  const endOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59, 59, 999).getTime();
  const at = (c: Commitment) => (c.due ? Date.parse(c.due) : Number.NaN);
  const dated = mine.filter((c) => !Number.isNaN(at(c))).sort((a, b) => at(a) - at(b));
  return [
    { title: "Overdue", items: dated.filter((c) => at(c) < now.getTime()) },
    { title: "Due today", items: dated.filter((c) => at(c) >= now.getTime() && at(c) <= endOfToday) },
    { title: "Later", items: dated.filter((c) => at(c) > endOfToday) },
    { title: "No date", items: mine.filter((c) => Number.isNaN(at(c))) },
  ].filter((s) => s.items.length > 0);
}

const TITLES: Record<CommitmentStatus | "due", string> = {
  done: "Marked done",
  dropped: "Removed: not a promise",
  open: "Back in the ledger",
  due: "Due date moved",
};

export const commitments = {
  of(accountId: string): Ledger {
    const found = ledgers()[accountId] ?? EMPTY;
    if (found.state === "idle") untracked(() => void load(accountId));
    return found;
  },
  refresh: (accountId: string) => void load(accountId),

  /** Marks a promise done or not one, reopens it, or moves its date; the toast offers Undo. */
  async set(accountId: string, item: Commitment, change: { status?: CommitmentStatus; due?: string | null }, undoing = false) {
    const before = untracked(() => ledgers()[accountId] ?? EMPTY);
    const closing = change.status !== undefined && change.status !== "open";
    patch(accountId, {
      open: closing ? before.open.filter((c) => c.id !== item.id) : before.open.map((c) => (c.id === item.id ? { ...c, ...change } : c)),
    });
    try {
      const answer = await call<{ prior: { status: CommitmentStatus; due: string | null } }>("triage.commitmentSet", {
        accountId, id: item.id, ...change,
      });
      await load(accountId);
      if (undoing) return;
      const prior = answer.prior;
      toast({
        id: `commitment-${item.id}`,
        kind: "success",
        title: TITLES[change.status ?? "due"],
        description: item.what,
        action: { label: "Undo", onAction: () => void commitments.set(accountId, item, { status: prior.status, due: prior.due }, true) },
      });
    } catch (error) {
      toast({ kind: "error", title: "The ledger could not be changed", description: error instanceof Error ? error.message : "" });
      await load(accountId);
    }
  },

  /** A reply to everyone on the message the promise came from: you write it and press Send. */
  reply(accountId: string, item: Commitment) {
    openCompose({ accountId, replyTo: { accountId, messageId: item.messageId, mode: "replyAll" } });
  },
};

export function resetCommitmentsForTests() {
  ledgers.set({});
}
