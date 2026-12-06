// Triage's state: one queue per Microsoft 365 mailbox, the conversation in
// front, and the run's undo stack (docs/TRIAGE.md, "The Triage screen").
// The backend owns the rules: `triage.queue` says what is waiting and the
// deadline choices, `triage.decide` changes the mailbox and records the
// decision, `triage.undo` puts it back. A decision leaves the screen at once
// and its request follows; a refused one comes back where it was.
//
// A reply is written here and sent by the user's press through the mailbox's
// outbox (its undo window included), never through Drafts. Only once the
// outbox says it went is the conversation archived and the copy in Sent
// given its follow-up (`triage.replied`); an undone or failed send brings the
// conversation back, and the reply opens in the composer.
import { batch, effect, signal, untracked } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { call } from "../../backend/client";
import { toast } from "../../ui";
import { deliveryStateOf, sendInlineReply, undoInlineReply, type InlineReplyMode } from "../compose/store";
import { reader } from "../reader";

export type Decision = "noise" | "digest" | "know" | "order" | "finance" | "act" | "bill" | "watch" | "travel";
export type Order = "newest" | "oldest";

export interface Person {
  name?: string;
  email?: string;
}

export interface Conversation {
  threadId: string;
  ids: string[];
  latestId: string;
  subject: string;
  from: Person;
  snippet: string;
  date: string;
  count: number;
  unread: boolean;
}

/** A message of a conversation, as the triage store holds it. */
export interface ThreadMessage {
  id: string;
  /** Where it was last seen: inbox, sent, archive or trash. */
  folder: string;
  date: string | null;
  from: Person;
  subject: string;
  snippet: string;
  unread: boolean;
}

export interface Thread {
  state: "loading" | "ready" | "error";
  /** Every message but the newest, oldest first. */
  earlier: ThreadMessage[];
}

export interface Deadline {
  id: string;
  label: string;
  /** The local day, `YYYY-MM-DD`. */
  date: string;
  /** The instant, RFC 3339. */
  due: string;
}

export interface Queue {
  state: "loading" | "ready" | "error";
  error: string;
  conversations: Conversation[];
  /** Every page of the Inbox was read (a very full one stops at the newest thousand). */
  complete: boolean;
  deadlines: Deadline[];
  /** Where this mailbox's run stands: the conversation in front. */
  at: number;
}

/** What a sent reply leaves behind: a date to chase them by, or to deliver by. */
export interface FollowUp {
  kind: "waiting" | "owe";
  due: string;
}

interface Step {
  accountId: string;
  conversation: Conversation;
  at: number;
  kind: "skip" | "reply" | Decision;
  /** A reply's send, while the outbox may still hold it. */
  sendId?: string;
  /** The decision's rows, once the backend has answered. */
  decisionIds: Promise<number[]>;
}

const EMPTY: Queue = { state: "loading", error: "", conversations: [], complete: true, deadlines: [], at: 0 };

const queues = signal<Record<string, Queue>>({});
const accountIdSignal = signal("");
const orderSignal = signal<Order>("newest");
const undoSignal = signal<Step[]>([]);
/** Conversations' earlier messages, by mailbox and conversation, as they are asked for. */
const threadsSignal = signal<Record<string, Thread>>({});
/** An earlier message shown in place of the newest, by mailbox and conversation. */
const viewingSignal = signal<{ key: string; id: string } | null>(null);
/** Replies being written, by mailbox and conversation: kept while the run lasts. */
const draftsSignal = signal<Record<string, string>>({});
interface Pending {
  step: Step;
  messageId: string;
  followUp: FollowUp | null;
}
/** Replies handed to the outbox and not yet settled, by send id. */
const pendingSignal = signal<Record<string, Pending>>({});
let sendSerial = 0;
let watching = false;

/** A press lands on the conversation it was aimed at: presses right after a
 * decision, before the next one can have been read, are dropped. */
let quietUntil = 0;
const QUIET_MS = 250;

/** The mailboxes Triage works on (Microsoft 365 only for now). */
export function triageAccounts(accounts: readonly AccountRef[]): AccountRef[] {
  return accounts.filter((a) => a.provider === "m365");
}

/** A mailbox tab's label: its domain, as the mailboxes are told apart by it. */
export function mailboxLabel(account: AccountRef): string {
  const at = account.email.indexOf("@");
  return at >= 0 ? account.email.slice(at + 1) : account.email;
}

function patch(accountId: string, change: Partial<Queue>) {
  const all = untracked(() => queues());
  queues.set({ ...all, [accountId]: { ...(all[accountId] ?? EMPTY), ...change } });
}

function queueOf(accountId: string): Queue {
  return queues()[accountId] ?? EMPTY;
}

function message(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error ?? "");
  return text || "Something went wrong";
}

/** The conversations whose reply is on its way: they are out of the queue until it settles. */
function inFlight(accountId: string): Set<string> {
  const pending = Object.values(untracked(() => pendingSignal()));
  return new Set(pending.filter((p) => p.step.accountId === accountId).map((p) => p.step.conversation.threadId));
}

async function load(accountId: string) {
  patch(accountId, { state: "loading", error: "" });
  try {
    const answer = await call<{ conversations: Conversation[]; complete: boolean; deadlines: Deadline[] }>(
      "triage.queue",
      { accountId, order: untracked(() => orderSignal()) },
    );
    patch(accountId, {
      state: "ready",
      conversations: (answer.conversations ?? []).filter((c) => !inFlight(accountId).has(c.threadId)),
      complete: answer.complete !== false,
      deadlines: answer.deadlines ?? [],
      at: 0,
    });
  } catch (error) {
    patch(accountId, { state: "error", error: message(error) });
  }
}

function remove(list: Conversation[], threadId: string): Conversation[] {
  return list.filter((c) => c.threadId !== threadId);
}

function insert(list: Conversation[], at: number, conversation: Conversation): Conversation[] {
  const rest = remove(list, conversation.threadId);
  const index = Math.max(0, Math.min(at, rest.length));
  return [...rest.slice(0, index), conversation, ...rest.slice(index)];
}

export const triage = {
  accountId: () => accountIdSignal(),
  order: () => orderSignal(),
  queue: (accountId: string) => queueOf(accountId),
  /** What still waits in a mailbox, for its tab. */
  count: (accountId: string) => queueOf(accountId).conversations.length,
  current(): Conversation | null {
    const q = queueOf(accountIdSignal());
    return q.conversations[q.at] ?? null;
  },
  canUndo: () => undoSignal().length > 0,
  /** Starts a run: every mailbox's queue, the first one with mail in front. */
  async start() {
    watchSends();
    const accounts = triageAccounts(untracked(() => app.accounts()));
    if (accounts.length === 0) return;
    const chosen = untracked(() => accountIdSignal());
    if (!accounts.some((a) => a.id === chosen)) accountIdSignal.set(accounts[0].id);
    undoSignal.set([]);
    await Promise.all(accounts.map((a) => load(a.id)));
  },
  open(accountId: string) {
    accountIdSignal.set(accountId);
  },
  setOrder(order: Order) {
    if (untracked(() => orderSignal()) === order) return;
    orderSignal.set(order);
    void triage.start();
  },
  retry(accountId: string) {
    void load(accountId);
  },

  /** Skip: nothing changes; the conversation goes to the end of this run. */
  skip() {
    const accountId = untracked(() => accountIdSignal());
    const q = untracked(() => queueOf(accountId));
    const conversation = q.conversations[q.at];
    if (!conversation || Date.now() < quietUntil) return;
    quietUntil = Date.now() + QUIET_MS;
    batch(() => {
      patch(accountId, { conversations: [...remove(q.conversations, conversation.threadId), conversation] });
      undoSignal.set([...untracked(() => undoSignal()), {
        accountId, conversation, at: q.at, kind: "skip", decisionIds: Promise.resolve([]),
      }]);
    });
  },

  /** Applies a decision to the conversation in front; `due` is Act's or Bill's deadline. */
  decide(decision: Decision, due?: string) {
    const accountId = untracked(() => accountIdSignal());
    const q = untracked(() => queueOf(accountId));
    const conversation = q.conversations[q.at];
    if (!conversation || Date.now() < quietUntil) return;
    quietUntil = Date.now() + QUIET_MS;
    const request = call<{ decisionIds: number[]; failedIds: string[]; error?: string | null }>("triage.decide", {
      accountId, threadId: conversation.threadId, ids: conversation.ids, decision, ...(due ? { due } : {}),
    });
    const step: Step = {
      accountId, conversation, at: q.at, kind: decision,
      decisionIds: request.then((r) => r.decisionIds ?? [], () => []),
    };
    batch(() => {
      patch(accountId, { conversations: remove(q.conversations, conversation.threadId) });
      undoSignal.set([...untracked(() => undoSignal()), step]);
    });
    void request.then(
      (answer) => {
        const failed = answer.failedIds?.length ?? 0;
        if (failed === 0) return;
        const whole = failed === conversation.ids.length;
        if (whole) putBack(step);
        toast({
          kind: "error",
          title: whole ? "That decision did not reach Outlook" : `${failed} of ${conversation.ids.length} messages were not changed`,
          description: `"${conversation.subject || "(no subject)"}"${answer.error ? ` · ${answer.error}` : ""}`,
        });
      },
      (error) => {
        putBack(step);
        toast({ kind: "error", title: "That decision did not reach Outlook", description: message(error) });
      },
    );
  },

  /** The earlier messages of a conversation, read from the store the first time they are asked for. */
  earlier(conversation: Conversation): Thread {
    const accountId = accountIdSignal();
    const key = draftKey(accountId, conversation);
    const found = threadsSignal()[key];
    if (!found) untracked(() => void loadThread(accountId, conversation));
    return found ?? { state: "loading", earlier: [] };
  },
  /** The message the reader shows for a conversation: the newest, or an earlier one chosen. */
  shown(conversation: Conversation): string {
    const viewing = viewingSignal();
    return viewing && viewing.key === draftKey(accountIdSignal(), conversation) ? viewing.id : conversation.latestId;
  },
  show(conversation: Conversation, id: string) {
    const key = draftKey(untracked(() => accountIdSignal()), conversation);
    viewingSignal.set(id === conversation.latestId ? null : { key, id });
  },

  /** The reply being written to the conversation in front. */
  draft(conversation: Conversation): string {
    return draftsSignal()[draftKey(accountIdSignal(), conversation)] ?? "";
  },
  setDraft(conversation: Conversation, text: string) {
    const key = draftKey(untracked(() => accountIdSignal()), conversation);
    draftsSignal.set({ ...untracked(() => draftsSignal()), [key]: text });
  },
  /** The message a reply answers is open (its headers are what the reply is built from). */
  canReply(conversation: Conversation): boolean {
    return reader.id() === conversation.latestId && !!reader.summary();
  },

  /** Sends the reply to the conversation in front: the user's press. The
   * conversation leaves the queue now and is archived when the reply has gone. */
  async reply(mode: InlineReplyMode, followUp: FollowUp | null): Promise<boolean> {
    const accountId = untracked(() => accountIdSignal());
    const q = untracked(() => queueOf(accountId));
    const conversation = q.conversations[q.at];
    if (!conversation || Date.now() < quietUntil) return false;
    const summary = untracked(() => reader.summary());
    if (untracked(() => reader.id()) !== conversation.latestId || !summary) {
      toast({ kind: "warning", title: "The message is still opening", description: "Send again in a moment." });
      return false;
    }
    quietUntil = Date.now() + QUIET_MS;
    const sendId = `triage-${Date.now().toString(36)}-${++sendSerial}`;
    const sent = await sendInlineReply({
      accountId, summary, originalBody: untracked(() => reader.bodyText()), mode,
      text: untracked(() => triage.draft(conversation)), sendId,
    });
    if (!sent.ok || !sent.messageId) {
      toast({ kind: "error", title: "The reply was not sent", description: sent.error ?? "" });
      return false;
    }
    const step: Step = { accountId, conversation, at: q.at, kind: "reply", sendId, decisionIds: Promise.resolve([]) };
    batch(() => {
      const now = untracked(() => queueOf(accountId));
      patch(accountId, { conversations: remove(now.conversations, conversation.threadId) });
      const drafts = { ...untracked(() => draftsSignal()) };
      delete drafts[draftKey(accountId, conversation)];
      draftsSignal.set(drafts);
      undoSignal.set([...untracked(() => undoSignal()), step]);
      pendingSignal.set({ ...untracked(() => pendingSignal()), [sendId]: { step, messageId: sent.messageId!, followUp } });
    });
    return true;
  },

  /** Takes back the run's last step: the mailbox is put back as it was and the
   * conversation returns to the front of its queue. */
  async undo() {
    const steps = untracked(() => undoSignal());
    const step = steps[steps.length - 1];
    if (!step) return;
    undoSignal.set(steps.slice(0, -1));
    if (step.kind === "reply") {
      // Only the outbox can take a reply back, and only within its undo window.
      if (step.sendId && undoInlineReply(step.accountId, step.sendId)) returned(step.sendId, "cancelled");
      else toast({ kind: "info", title: "That reply has already gone", description: "A sent reply cannot be called back." });
      return;
    }
    putBack(step);
    if (step.kind === "skip") return;
    const ids = await step.decisionIds;
    if (ids.length === 0) return;
    try {
      const answer = await call<{ failedIds: string[]; error?: string | null }>("triage.undo", {
        accountId: step.accountId, decisionIds: ids,
      });
      if ((answer.failedIds?.length ?? 0) > 0) {
        toast({ kind: "error", title: "Undo did not reach Outlook for every message", description: answer.error ?? "" });
      }
    } catch (error) {
      toast({ kind: "error", title: "Undo did not reach Outlook", description: message(error) });
    }
  },
};

function draftKey(accountId: string, conversation: Conversation): string {
  return `${accountId}\n${conversation.threadId}`;
}

async function loadThread(accountId: string, conversation: Conversation) {
  const key = draftKey(accountId, conversation);
  threadsSignal.set({ ...untracked(() => threadsSignal()), [key]: { state: "loading", earlier: [] } });
  try {
    const answer = await call<{ messages: ThreadMessage[] }>("triage.conversation", {
      accountId, threadId: conversation.threadId,
    });
    const earlier = (answer.messages ?? []).filter((m) => m.id !== conversation.latestId);
    threadsSignal.set({ ...untracked(() => threadsSignal()), [key]: { state: "ready", earlier } });
  } catch {
    threadsSignal.set({ ...untracked(() => threadsSignal()), [key]: { state: "error", earlier: [] } });
  }
}

function settle(sendId: string) {
  const all = { ...untracked(() => pendingSignal()) };
  const pending = all[sendId];
  delete all[sendId];
  pendingSignal.set(all);
  return pending;
}

/** Follows each reply through the outbox: sent, it is filed; anything else
 * brings the conversation back. */
function watchSends() {
  if (watching) return;
  watching = true;
  effect(() => {
    for (const [sendId, pending] of Object.entries(pendingSignal())) {
      const state = deliveryStateOf(pending.step.accountId, sendId);
      if (state === "sent") untracked(() => void filed(sendId));
      else if (state === "failed" || state === "unknown" || state === "cancelled") untracked(() => returned(sendId, state));
    }
  });
}

async function filed(sendId: string) {
  const pending = settle(sendId);
  if (!pending) return;
  const { step, messageId, followUp } = pending;
  try {
    const answer = await call<{ failedIds: string[]; followUp: string; error?: string | null }>("triage.replied", {
      accountId: step.accountId, threadId: step.conversation.threadId, ids: step.conversation.ids,
      messageId, sentAt: new Date().toISOString(), ...(followUp ? { followUp } : {}),
    });
    if ((answer.failedIds?.length ?? 0) > 0) {
      toast({ kind: "error", title: "The reply went, but the conversation was not archived", description: step.conversation.subject });
    }
    if (answer.followUp === "notFound" || answer.followUp === "failed") {
      toast({
        kind: "warning",
        title: "The reply went, but its follow-up was not set",
        description: "Its copy in Sent was not found in time. Flag it in Sent Items.",
      });
    }
  } catch (error) {
    toast({ kind: "error", title: "The reply went, but filing it failed", description: message(error) });
  }
}

function returned(sendId: string, state: string) {
  const pending = settle(sendId);
  if (!pending) return;
  putBack(pending.step);
  if (state === "unknown") {
    toast({ kind: "warning", title: "Not sure the reply went", description: "Check Sent Items before replying again." });
  } else if (state === "failed") {
    toast({ kind: "error", title: "The reply was not sent", description: "It is back in the composer." });
  }
}

function putBack(step: Step) {
  batch(() => {
    const q = untracked(() => queueOf(step.accountId));
    patch(step.accountId, { conversations: insert(q.conversations, step.at, step.conversation), at: step.at });
    accountIdSignal.set(step.accountId);
  });
}
