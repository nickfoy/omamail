// Follow-ups on sent mail (docs/TRIAGE.md, "Sent follow-ups"): what each
// mailbox is waiting on or owes, and the recent sends that have no follow-up
// yet. The backend clears a follow-up when its conversation is answered; here
// you set, extend or finish one, with Undo. Nothing here sends: Nudge opens a
// reply in the composer.
import { signal, untracked } from "nsh";
import { call } from "../../backend/client";
import { toast } from "../../ui";
import { openCompose } from "../compose/store";
import { lanes, type Deadline } from "./store";

export type FollowUpKind = "waiting" | "owe";

export interface FollowUpItem {
  id: string;
  threadId: string;
  subject: string;
  to: string[];
  kind: FollowUpKind | null;
  /** RFC 3339, for an open follow-up. */
  due: string | null;
  sentAt: string | null;
  /** Why it was cleared, for one cleared this time. */
  reason?: string | null;
  /** For a send with none: the follow-up the commitment ledger read in it. */
  suggestion?: { kind: FollowUpKind; due: string | null; what: string } | null;
}

export interface FollowUps {
  state: "idle" | "loading" | "ready" | "error";
  open: FollowUpItem[];
  unset: FollowUpItem[];
  cleared: FollowUpItem[];
  deadlines: Deadline[];
}

const EMPTY: FollowUps = { state: "idle", open: [], unset: [], cleared: [], deadlines: [] };
const listsSignal = signal<Record<string, FollowUps>>({});
const outlook = lanes(2);

function patch(accountId: string, change: Partial<FollowUps>) {
  const all = untracked(() => listsSignal());
  listsSignal.set({ ...all, [accountId]: { ...(all[accountId] ?? EMPTY), ...change } });
}

async function load(accountId: string) {
  patch(accountId, { state: "loading" });
  try {
    const answer = await call<Omit<FollowUps, "state">>("triage.followUps", { accountId });
    patch(accountId, {
      state: "ready",
      open: answer.open ?? [],
      unset: answer.unset ?? [],
      cleared: answer.cleared ?? [],
      deadlines: answer.deadlines ?? [],
    });
  } catch {
    patch(accountId, { state: "error" });
  }
}

/** Open follow-ups by when they are due: overdue, today, later. */
export function followUpSections(open: FollowUpItem[], now: Date): { title: string; items: FollowUpItem[] }[] {
  const endOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 23, 59, 59, 999).getTime();
  const at = (f: FollowUpItem) => (f.due ? Date.parse(f.due) : Number.POSITIVE_INFINITY);
  const sorted = [...open].sort((a, b) => at(a) - at(b));
  return [
    { title: "Overdue", items: sorted.filter((f) => at(f) < now.getTime()) },
    { title: "Due today", items: sorted.filter((f) => at(f) >= now.getTime() && at(f) <= endOfToday) },
    { title: "Later", items: sorted.filter((f) => at(f) > endOfToday) },
  ].filter((s) => s.items.length > 0);
}

/** What a follow-up item looks like once `kind` is applied: where it moves, or that it goes. */
export function applied(lists: FollowUps, item: FollowUpItem, kind: FollowUpKind | "done" | "none", due?: string): FollowUps {
  const without = (list: FollowUpItem[]) => list.filter((f) => f.id !== item.id);
  if (kind === "done" || kind === "none") return { ...lists, open: without(lists.open), unset: without(lists.unset) };
  return { ...lists, open: [...without(lists.open), { ...item, kind, due: due ?? null }], unset: without(lists.unset) };
}

const DONE_TITLES: Record<string, string> = {
  waiting: "Waiting on them",
  owe: "You owe them",
  done: "Follow-up done",
  none: "No follow-up for this send",
};

export const followUps = {
  of(accountId: string): FollowUps {
    const found = listsSignal()[accountId] ?? EMPTY;
    if (found.state === "idle") untracked(() => void load(accountId));
    return found;
  },
  refresh: (accountId: string) => void load(accountId),

  /** Sets, extends or finishes a follow-up; the toast offers Undo. */
  async set(accountId: string, item: FollowUpItem, kind: FollowUpKind | "done" | "none", due?: string) {
    const before = untracked(() => listsSignal()[accountId] ?? EMPTY);
    patch(accountId, applied(before, item, kind, due));
    try {
      const answer = await outlook(accountId, () =>
        call<{ failedIds: string[]; decisionIds: number[]; error?: string | null }>("triage.followUpSet", {
          accountId, threadId: item.threadId, id: item.id, kind, ...(due ? { due } : {}),
        }),
      );
      if ((answer.failedIds?.length ?? 0) > 0) {
        toast({ kind: "error", title: "That follow-up did not reach Outlook", description: `"${item.subject}"${answer.error ? ` · ${answer.error}` : ""}` });
        await load(accountId);
        return;
      }
      const ids = answer.decisionIds ?? [];
      toast({
        id: `followup-${item.id}`,
        kind: "success",
        title: DONE_TITLES[kind] ?? "Follow-up changed",
        description: `"${item.subject}"`,
        ...(ids.length > 0 ? { action: { label: "Undo", onAction: () => void followUps.undo(accountId, ids) } } : {}),
      });
    } catch (error) {
      toast({ kind: "error", title: "That follow-up did not reach Outlook", description: error instanceof Error ? error.message : "" });
      await load(accountId);
    }
  },

  async undo(accountId: string, decisionIds: number[]) {
    try {
      const answer = await outlook(accountId, () =>
        call<{ failedIds: string[]; error?: string | null }>("triage.undo", { accountId, decisionIds }),
      );
      if ((answer.failedIds?.length ?? 0) > 0) {
        toast({ kind: "error", title: "Undo did not reach Outlook", description: answer.error ?? "" });
      }
    } catch (error) {
      toast({ kind: "error", title: "Undo did not reach Outlook", description: error instanceof Error ? error.message : "" });
    }
    await load(accountId);
  },

  /** A reply to everyone on the send, in the composer: you write the chaser and press Send. */
  nudge(accountId: string, item: FollowUpItem) {
    openCompose({ accountId, replyTo: { accountId, messageId: item.id, mode: "replyAll" } });
  },
};

export function resetFollowUpsForTests() {
  listsSignal.set({});
}
