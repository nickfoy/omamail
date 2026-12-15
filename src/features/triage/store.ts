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
import * as Unsub from "../../mail/message/unsubscribe";
import { Backend } from "omamail-native";
import { briefOf, readAhead, requestBrief, type BriefState } from "./brief";

export type Decision = "done" | "noise" | "digest" | "know" | "order" | "finance" | "act" | "bill" | "watch" | "travel" | "invite";
export type Response = "accept" | "tentative" | "decline";

/** A meeting request's event, as Outlook's calendar has it. */
export interface Invitation {
  subject: string;
  start: string | null;
  end: string | null;
  allDay: boolean;
  location: string;
  organizer: Person;
  /** The answer already given, or `none`. */
  response: Response | "none";
  cancelled: boolean;
  /** Busy time in the calendar that overlaps it. */
  clashes: { subject: string; start: string | null; end: string | null }[];
}
export type Order = "priority" | "newest" | "oldest";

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
  /** The earliest queued message's date: how long the conversation has waited. */
  oldest?: string;
  /** The newest sender is on the client list. */
  client?: boolean;
  /** A client's wait, from their oldest message you have not answered, in working hours. */
  clock?: { since: string; hours: number; over: boolean } | null;
  /** The newest sender is new: never corresponded with, no rule. */
  screen?: boolean;
  /**
   * The suggestion: OpenAI's reading of the text when it has read it (`by: "openai"`), else
   * learning's, whose `confidence` is measured and null until there is enough history.
   */
  suggestion?: Suggestion | null;
  /** Learning's own suggestion, beside OpenAI's. */
  learned?: Suggestion | null;
  /** OpenAI has not read it yet: it waits for you rather than pile on learning's word. */
  reading?: boolean;
  /** Pre-triage: filed without you (`auto`), waiting in its pile, or one at a time. */
  band?: "auto" | "pile" | "you";
  /** A problem that always reaches you: "Travel cancelled", "Delivery problem", ... */
  exception?: string | null;
  /** New mail in a conversation you watch. */
  watched?: boolean;
  /** New mail in a trip's conversation. */
  trip?: boolean;
}

/** The filing decisions that have piles, in the order the piles are shown. */
export const PILES: Decision[] = ["done", "noise", "digest", "order", "finance", "know", "travel", "watch"];

/** The fewest conversations that make a pile. */
export const MIN_PILE = 2;

export interface Pile {
  decision: Decision;
  conversations: Conversation[];
}

/** A pile's conversations under their sender's domain, the biggest group first, then by domain. */
export function byDomain(conversations: Conversation[]): { domain: string; conversations: Conversation[] }[] {
  const groups = new Map<string, Conversation[]>();
  for (const c of conversations) {
    const email = (c.from?.email ?? "").trim().toLowerCase();
    const domain = email.includes("@") ? email.slice(email.lastIndexOf("@") + 1) : "(no address)";
    groups.set(domain, [...(groups.get(domain) ?? []), c]);
  }
  return [...groups.entries()]
    .map(([domain, list]) => ({ domain, conversations: list }))
    .sort((a, b) => b.conversations.length - a.conversations.length || a.domain.localeCompare(b.domain));
}

/**
 * Conversations under their sender's address, each sender where its first conversation stands:
 * the Screener answers for an address, so it shows one row for each.
 */
export function bySender(conversations: Conversation[]): { key: string; conversations: Conversation[] }[] {
  const groups = new Map<string, Conversation[]>();
  for (const c of conversations) {
    const key = (c.from?.email ?? "").trim().toLowerCase() || c.threadId;
    groups.set(key, [...(groups.get(key) ?? []), c]);
  }
  return [...groups.entries()].map(([key, list]) => ({ key, conversations: list }));
}

export interface Suggestion {
  decision: string;
  confidence: number | null;
  score: number;
  /** The evidence, in a phrase: "you replied to 6 of 8 from this sender". */
  reason: string;
  /** Where it came from: OpenAI reading the text, learning, or the TLDR when learning was unsure. */
  by?: "openai" | "model" | "tldr";
}

/** A domain history says may be a client. */
export interface ClientSuggestion {
  key: string;
  replied: number;
  threads: number;
}

/** A suggestion learning is sure enough of to put a star on. */
export const SURE = 0.6;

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

/** What a sender rule does with their mail: filed as this decision, without you. */
export type Rule = "noise" | "digest" | "finance" | "order";
export interface SenderRule {
  /** An address, or `@domain` for everyone there. */
  pattern: string;
  rule: string;
}

/** What the sender rules filed when a mailbox's queue was read. */
export interface RuleRun {
  state: "filing" | "done";
  filed: number;
  failed: number;
  decisionIds: number[];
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
  /** Conversations OpenAI is still reading, and why it stopped, if it did. */
  reading?: number;
  classifierError?: string | null;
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
  /** A sender rule this step set, and the one it replaced, for Undo. */
  rule?: { pattern: string; prior: string | null };
  /** A reply's send, while the outbox may still hold it. */
  sendId?: string;
  /** The decision's rows, once the backend has answered. */
  decisionIds: Promise<number[]>;
  /** Steps taken by one press (a pile's Accept all) share a group, and Undo takes them back together. */
  group?: number;
}

const EMPTY: Queue = { state: "loading", error: "", conversations: [], complete: true, deadlines: [], at: 0 };

const queues = signal<Record<string, Queue>>({});
const accountIdSignal = signal("");
const orderSignal = signal<Order>("priority");
const undoSignal = signal<Step[]>([]);
/** What each mailbox's sender rules filed on this run. */
const ruleRunsSignal = signal<Record<string, RuleRun>>({});
/** Mailboxes whose new senders were left for later on this run. */
const screenLaterSignal = signal<Record<string, true>>({});
/** Mailboxes whose piles are left for later: their conversations join Needs you. */
const pilesLaterSignal = signal<Record<string, true>>({});
/** Conversations taken out of their pile ("Not this"): they wait in Needs you. */
const unpiledSignal = signal<Record<string, true>>({});
let groupSerial = 0;
export type ScreenAnswer = "yes" | "client" | "digest" | "no";
const suggestionsSignal = signal<{ state: "idle" | "loading" | "ready"; list: ClientSuggestion[] }>({ state: "idle", list: [] });
/** Client domains you said no to; kept in the app's settings (`triage.json`). */
const CONFIG = "triage.json";
const dismissedSignal = signal<string[] | null>(null);

function dismissed(): string[] {
  const known = dismissedSignal();
  if (known) return known;
  let list: string[] = [];
  try {
    const value = JSON.parse(String(Backend.readConfig(CONFIG) ?? "{}"));
    if (Array.isArray(value?.notClients)) list = value.notClients.filter((k: unknown) => typeof k === "string");
  } catch {
    // An unreadable file is no dismissals.
  }
  untracked(() => dismissedSignal.set(list));
  return list;
}

async function loadSuggestions() {
  suggestionsSignal.set({ state: "loading", list: [] });
  try {
    const answer = await call<{ suggestions: ClientSuggestion[] }>("triage.clientSuggestions", {});
    suggestionsSignal.set({ state: "ready", list: answer.suggestions ?? [] });
  } catch {
    suggestionsSignal.set({ state: "ready", list: [] });
  }
}

const clientsSignal = signal<{ state: "idle" | "loading" | "ready" | "error"; clients: { key: string; name: string }[] }>({ state: "idle", clients: [] });
const rulesSignal = signal<{ state: "idle" | "loading" | "ready" | "error"; rules: SenderRule[] }>({ state: "idle", rules: [] });
/** Conversations' earlier messages, by mailbox and conversation, as they are asked for. */
const threadsSignal = signal<Record<string, Thread>>({});
/** An earlier message shown in place of the newest, by mailbox and conversation. */
const viewingSignal = signal<{ key: string; id: string } | null>(null);
/** The newest message's invitation, by mailbox and message: `null` when it is not one. */
const invitationsSignal = signal<Record<string, { state: "loading" | "ready"; invitation: Invitation | null }>>({});
/** An answer on its way to the calendar, by mailbox and conversation. */
const answeringSignal = signal("");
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
    const answer = await call<{
      conversations: Conversation[]; ruled?: (Conversation & { rule: Rule })[]; answered?: Conversation[];
      complete: boolean; deadlines: Deadline[]; reading?: number; classifierError?: string | null;
    }>("triage.queue", { accountId, order: untracked(() => orderSignal()) });
    void fileByRules(accountId, answer.ruled ?? []);
    void fileAnswered(accountId, (answer.answered ?? []).filter((c) => !inFlight(accountId).has(c.threadId)));
    patch(accountId, {
      state: "ready",
      conversations: (answer.conversations ?? []).filter((c) => !inFlight(accountId).has(c.threadId)),
      complete: answer.complete !== false,
      deadlines: answer.deadlines ?? [],
      at: 0,
      reading: answer.reading ?? 0,
      classifierError: answer.classifierError ?? null,
    });
    if ((answer.reading ?? 0) > 0) watchReading(accountId);
    readAhead(accountId, untracked(() => queueOf(accountId)).conversations.map((c) => c.latestId));
  } catch (error) {
    patch(accountId, { state: "error", error: message(error) });
  }
}

const REBAND_MS = 6_000;
/** About five minutes of asking, then the next queue read picks up the rest. */
const REBAND_TRIES = 50;
const rebanding = new Set<string>();

/** Field by field, what OpenAI's reading changes of a listed conversation. */
export interface Reband {
  threadId: string;
  suggestion?: Suggestion | null;
  learned?: Suggestion | null;
  band?: Conversation["band"];
  reading?: boolean;
}

/** The queue with new suggestions and bands, in place: nothing moves and the one in front stays. */
/**
 * Runs work at most `n` at a time per key, in the order it was asked for. Outlook takes a few
 * requests at a time per mailbox and each decision has its own deadline: a pile sent all at once
 * left its last decisions waiting until they timed out (`m365_timeout`).
 */
export function lanes(n: number) {
  const running = new Map<string, number>();
  const waiting = new Map<string, (() => void)[]>();
  return function run<T>(key: string, work: () => Promise<T>): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const start = () => {
        running.set(key, (running.get(key) ?? 0) + 1);
        Promise.resolve().then(work).then(resolve, reject).finally(() => {
          running.set(key, (running.get(key) ?? 1) - 1);
          waiting.get(key)?.shift()?.();
        });
      };
      if ((running.get(key) ?? 0) < n) start();
      else waiting.set(key, [...(waiting.get(key) ?? []), start]);
    });
  };
}

/** Decisions and undos reach Outlook two at a time per mailbox. */
const outlook = lanes(2);

export function applyRebands(q: Queue, updates: Reband[]): Conversation[] {
  const byThread = new Map(updates.map((u) => [u.threadId, u]));
  const front = q.conversations[q.at]?.threadId;
  return q.conversations.map((c) => {
    const u = byThread.get(c.threadId);
    if (!u) return c;
    const next = { ...c, suggestion: u.suggestion ?? null, learned: u.learned ?? null, reading: u.reading === true };
    // The conversation in front stays where it is, in Needs you.
    return c.threadId === front ? next : { ...next, band: u.band ?? c.band };
  });
}

/** While OpenAI reads a mailbox's conversations, brings its verdicts in as they come. */
function watchReading(accountId: string) {
  if (rebanding.has(accountId)) return;
  rebanding.add(accountId);
  void (async () => {
    try {
      for (let i = 0; i < REBAND_TRIES; i++) {
        await new Promise((resolve) => setTimeout(resolve, REBAND_MS));
        const answer = await call<{ conversations: Reband[]; reading: number; classifierError: string | null }>(
          "triage.rebands", { accountId },
        );
        const q = untracked(() => queueOf(accountId));
        if (q.state !== "ready") return;
        patch(accountId, {
          conversations: applyRebands(q, answer.conversations ?? []),
          reading: answer.reading ?? 0,
          classifierError: answer.classifierError ?? null,
        });
        if ((answer.reading ?? 0) === 0 || answer.classifierError) return;
      }
    } catch {
      // The next queue read tries again.
    } finally {
      rebanding.delete(accountId);
    }
  })();
}

/** Files what the sender rules decide, one conversation at a time, behind the queue. */
async function fileByRules(accountId: string, ruled: (Conversation & { rule: Rule })[]) {
  const set = (run: RuleRun) => ruleRunsSignal.set({ ...untracked(() => ruleRunsSignal()), [accountId]: run });
  if (ruled.length === 0) {
    const { [accountId]: _, ...rest } = untracked(() => ruleRunsSignal());
    ruleRunsSignal.set(rest);
    return;
  }
  const run: RuleRun = { state: "filing", filed: 0, failed: 0, decisionIds: [] };
  set(run);
  for (const conversation of ruled) {
    try {
      const answer = await call<{ decisionIds: number[]; failedIds: string[] }>("triage.decide", {
        accountId, threadId: conversation.threadId, ids: conversation.ids, decision: conversation.rule, source: "rule",
      });
      run.decisionIds = [...run.decisionIds, ...(answer.decisionIds ?? [])];
      if ((answer.failedIds?.length ?? 0) === conversation.ids.length) run.failed += 1;
      else run.filed += 1;
    } catch {
      run.failed += 1;
    }
    set({ ...run });
  }
  set({ ...run, state: "done" });
}

/** Files the conversations you already answered (in Outlook, on a phone, or a Triage reply whose
 * filing did not finish) as replies, behind the queue; they show in Auto-triaged with Undo. One
 * that could not be filed comes back into the queue. */
async function fileAnswered(accountId: string, answered: Conversation[]) {
  for (const conversation of answered) {
    let filed = false;
    try {
      const answer = await call<{ failedIds: string[] }>("triage.decide", {
        accountId, threadId: conversation.threadId, ids: conversation.ids, decision: "reply", source: "implicit",
      });
      filed = (answer.failedIds?.length ?? 0) < conversation.ids.length;
    } catch {
      // It stays in the Inbox: it is yours to decide.
    }
    if (filed) continue;
    const q = untracked(() => queueOf(accountId));
    if (!q.conversations.some((c) => c.threadId === conversation.threadId)) {
      patch(accountId, { conversations: [...q.conversations, conversation] });
    }
  }
}

/** The pattern of a rule for a conversation's sender: their address, or their domain. */
export function senderPattern(conversation: Conversation, scope: "address" | "domain"): string {
  const email = (conversation.from?.email ?? "").trim().toLowerCase();
  const at = email.lastIndexOf("@");
  if (at < 0) return "";
  return scope === "domain" ? email.slice(at) : email;
}

async function loadClients() {
  clientsSignal.set({ ...untracked(() => clientsSignal()), state: "loading" });
  try {
    const answer = await call<{ clients: { key: string; name: string }[] }>("triage.clients", {});
    clientsSignal.set({ state: "ready", clients: answer.clients ?? [] });
  } catch {
    clientsSignal.set({ ...untracked(() => clientsSignal()), state: "error" });
  }
}

/** Whether a sender is covered by a client list entry: their address, or their domain. */
function covers(key: string, email: string | undefined): boolean {
  const sender = (email ?? "").trim().toLowerCase();
  return sender !== "" && (sender === key || sender.slice(sender.lastIndexOf("@") + 1) === key);
}

/** Every queued conversation from a sender is no longer a new sender's, in every mailbox. */
function screened(email: string) {
  const all = untracked(() => queues());
  const next: Record<string, Queue> = {};
  for (const [accountId, q] of Object.entries(all)) {
    next[accountId] = {
      ...q,
      conversations: q.conversations.map((c) => (covers(email, c.from?.email) ? { ...c, screen: false } : c)),
    };
  }
  queues.set(next);
}

/** Marks every queued conversation from a client list entry's senders, in every mailbox. */
function markQueued(key: string, client: boolean) {
  const all = untracked(() => queues());
  const next: Record<string, Queue> = {};
  for (const [accountId, q] of Object.entries(all)) {
    next[accountId] = {
      ...q,
      conversations: q.conversations.map((c) => (covers(key, c.from?.email) ? { ...c, client } : c)),
    };
  }
  queues.set(next);
}

async function loadRules() {
  rulesSignal.set({ ...untracked(() => rulesSignal()), state: "loading" });
  try {
    const answer = await call<{ rules: SenderRule[] }>("triage.rules", {});
    rulesSignal.set({ state: "ready", rules: answer.rules ?? [] });
  } catch {
    rulesSignal.set({ ...untracked(() => rulesSignal()), state: "error" });
  }
}

/** Applies a decision to one queued conversation: it leaves the queue at once,
 * and comes back if Outlook refuses the change. */
function decideOn(
  accountId: string, conversation: Conversation, decision: Decision, due?: string, rule?: Promise<Step["rule"]>,
  group?: number,
): Step {
  const q = untracked(() => queueOf(accountId));
  const at = Math.max(0, q.conversations.findIndex((c) => c.threadId === conversation.threadId));
  // What was suggested goes with what you chose: that is how suggestions are measured.
  const shown = untracked(() => triage.suggested(conversation));
  const request = outlook(accountId, () => call<{ decisionIds: number[]; failedIds: string[]; error?: string | null }>("triage.decide", {
    accountId, threadId: conversation.threadId, ids: conversation.ids, decision, ...(due ? { due } : {}),
    ...(shown ? { suggested: shown.decision, confidence: shown.confidence } : {}),
  }));
  const step: Step = {
    accountId, conversation, at, kind: decision, group,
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
  void rule?.then((set) => { step.rule = set; });
  return step;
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
  /** Reads a mailbox's queue again. */
  reload: (accountId: string) => load(accountId),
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
  decide(decision: Decision, due?: string, rule?: Promise<Step["rule"]>): Step | null {
    const accountId = untracked(() => accountIdSignal());
    const q = untracked(() => queueOf(accountId));
    const conversation = q.conversations[q.at];
    if (!conversation || Date.now() < quietUntil) return null;
    quietUntil = Date.now() + QUIET_MS;
    return decideOn(accountId, conversation, decision, due, rule);
  },

  /** What the sender rules filed in a mailbox on this run. */
  ruleRun: (accountId: string): RuleRun | null => ruleRunsSignal()[accountId] ?? null,
  /** Puts back everything the sender rules filed in a mailbox, and reads its queue again. */
  async undoRuleRun(accountId: string) {
    const run = untracked(() => ruleRunsSignal())[accountId];
    if (!run || run.state !== "done") return;
    const { [accountId]: _, ...rest } = untracked(() => ruleRunsSignal());
    ruleRunsSignal.set(rest);
    try {
      const answer = await call<{ failedIds: string[]; error?: string | null }>("triage.undo", {
        accountId, decisionIds: run.decisionIds,
      });
      if ((answer.failedIds?.length ?? 0) > 0) {
        toast({ kind: "error", title: "Undo did not reach Outlook for every message", description: answer.error ?? "" });
      }
    } catch (error) {
      toast({ kind: "error", title: "Undo did not reach Outlook", description: message(error) });
    }
    // The rules would only file them again: the queue shows them this time.
    const q = untracked(() => queueOf(accountId));
    patch(accountId, { state: "loading" });
    try {
      const again = await call<{ conversations: Conversation[]; ruled?: Conversation[] }>("triage.queue", {
        accountId, order: untracked(() => orderSignal()),
      });
      const back = (again.ruled ?? []).filter((c) => !q.conversations.some((k) => k.threadId === c.threadId));
      patch(accountId, { state: "ready", conversations: [...back, ...(again.conversations ?? []).filter((c) => !inFlight(accountId).has(c.threadId))], at: 0 });
    } catch (error) {
      patch(accountId, { state: "error", error: message(error) });
    }
  },

  /**
   * Always: files this conversation as `rule` now, and every later one from the
   * sender (their address, or everyone at their domain) without asking.
   */
  always(rule: Rule, scope: "address" | "domain") {
    const conversation = untracked(() => triage.current());
    if (!conversation) return;
    const pattern = senderPattern(conversation, scope);
    if (pattern === "") return;
    const saved = call<{ prior: string | null }>("triage.rule", { pattern, rule }).then(
      (answer) => ({ pattern, prior: answer.prior ?? null }),
      (error) => {
        toast({ kind: "error", title: "The rule was not saved", description: message(error) });
        return undefined;
      },
    );
    const step = triage.decide(rule, undefined, saved);
    if (step) void saved.then(() => { if (untracked(() => rulesSignal()).state !== "idle") void loadRules(); });
  },

  /** Whether the message in front offers an unsubscribe the app can do on the web, by itself. */
  canUnsubscribe(conversation: Conversation): boolean {
    return reader.id() === conversation.latestId && Unsub.plan(reader.unsubscribeInfo(), false) === "post";
  },
  /** Unsubscribe + Noise forever: the list's one-click unsubscribe, then Always Noise for the sender. */
  unsubscribe() {
    const conversation = untracked(() => triage.current());
    if (!conversation) return;
    const info = untracked(() => reader.unsubscribeInfo());
    const posting = untracked(() => triage.canUnsubscribe(conversation)) && Unsub.isPostableUrl(info.postUrl);
    triage.always("noise", "address");
    if (!posting) return;
    void call<{ status?: number }>("public.unsubscribe", { url: String(info.postUrl) }).then(
      (answer) => {
        const status = Number(answer?.status ?? 0);
        if (status >= 200 && status < 300) return;
        toast({
          kind: "info",
          title: "The list did not confirm the unsubscribe",
          description: `Its mail is filed as Noise from now on anyway${status ? ` (${status})` : ""}.`,
        });
      },
      () => toast({
        kind: "info",
        title: "The unsubscribe request did not go through",
        description: "Its mail is filed as Noise from now on anyway.",
      }),
    );
  },

  /**
   * Puts the conversation's sender on the client list (their domain, or their
   * address at a public mail domain), or takes them off.
   */
  async markClient(conversation: Conversation, client: boolean) {
    try {
      const answer = await call<{ key: string }>("triage.client", { sender: conversation.from?.email ?? "", client });
      markQueued(answer.key, client);
      if (untracked(() => clientsSignal()).state !== "idle") void loadClients();
    } catch (error) {
      toast({ kind: "error", title: "The client list was not changed", description: message(error) });
    }
  },
  /** The client list, read the first time it is asked for. */
  clients() {
    const found = clientsSignal();
    if (found.state === "idle") untracked(() => void loadClients());
    return found;
  },
  /** Domains history says may be clients, less the ones you said no to and the listed ones. */
  clientSuggestions(): ClientSuggestion[] {
    const found = suggestionsSignal();
    if (found.state === "idle") untracked(() => void loadSuggestions());
    const no = dismissed();
    const listed = clientsSignal().clients.map((c) => c.key);
    return found.list.filter((c) => !no.includes(c.key) && !listed.includes(c.key));
  },
  /** Not a client: the suggestion is not made again. */
  dismissClient(key: string) {
    const next = [...new Set([...untracked(() => dismissed()), key])];
    dismissedSignal.set(next);
    try {
      let file: Record<string, unknown> = {};
      try {
        file = JSON.parse(String(Backend.readConfig(CONFIG) ?? "{}")) ?? {};
      } catch {
        file = {};
      }
      void Promise.resolve(Backend.writeConfig(CONFIG, JSON.stringify({ ...file, notClients: next }))).catch(
        (error: unknown) => toast({ kind: "error", title: "That was not saved", description: message(error) }),
      );
    } catch (error) {
      toast({ kind: "error", title: "That was not saved", description: message(error) });
    }
  },

  /** Adds a domain or address typed by hand; answers whether it was taken. */
  async addClient(key: string): Promise<boolean> {
    try {
      const answer = await call<{ key: string }>("triage.client", { key, client: true });
      markQueued(answer.key, true);
      await loadClients();
      return true;
    } catch {
      return false;
    }
  },
  async removeClient(key: string) {
    try {
      await call("triage.client", { key, client: false });
      markQueued(key, false);
    } catch (error) {
      toast({ kind: "error", title: "The client list was not changed", description: message(error) });
    }
    await loadClients();
  },

  /**
   * A mailbox's piles: confident filing suggestions waiting for Accept all, unless left for later.
   * One conversation is not a pile: it waits in Needs you with its suggestion.
   */
  piles(accountId: string): Pile[] {
    if (pilesLaterSignal()[accountId]) return [];
    const out = unpiledSignal();
    const waiting = queueOf(accountId).conversations.filter(
      (c) => c.band === "pile" && c.screen !== true && !out[`${accountId}\n${c.threadId}`],
    );
    return PILES.map((decision) => ({
      decision,
      conversations: waiting.filter((c) => c.suggestion?.decision === decision),
    })).filter((p) => p.conversations.length >= MIN_PILE);
  },
  /** Applies a whole pile; one Undo takes it all back. */
  acceptPile(decision: Decision) {
    const accountId = untracked(() => accountIdSignal());
    const pile = untracked(() => triage.piles(accountId)).find((p) => p.decision === decision);
    if (!pile) return;
    const group = ++groupSerial;
    for (const c of pile.conversations) decideOn(accountId, c, decision, undefined, undefined, group);
  },
  /** Applies some of a pile (one domain's) as suggested; one Undo takes them all back. */
  acceptSome(decision: Decision, conversations: Conversation[]) {
    const accountId = untracked(() => accountIdSignal());
    const group = ++groupSerial;
    for (const c of conversations) decideOn(accountId, c, decision, undefined, undefined, group);
  },
  /** Takes several conversations out of their pile to Needs you. */
  unpileSome(conversations: Conversation[]) {
    const accountId = untracked(() => accountIdSignal());
    const next = { ...untracked(() => unpiledSignal()) };
    for (const c of conversations) next[`${accountId}\n${c.threadId}`] = true;
    unpiledSignal.set(next);
  },
  /** Applies one conversation of a pile as suggested. */
  acceptOne(conversation: Conversation) {
    const decision = conversation.suggestion?.decision as Decision | undefined;
    if (!decision || !PILES.includes(decision)) return;
    decideOn(untracked(() => accountIdSignal()), conversation, decision);
  },
  /** Takes a conversation out of its pile: it waits in Needs you, and your decision there teaches the model. */
  unpile(conversation: Conversation) {
    const key = `${untracked(() => accountIdSignal())}\n${conversation.threadId}`;
    unpiledSignal.set({ ...untracked(() => unpiledSignal()), [key]: true });
  },
  /** Leaves this mailbox's piles for later: their conversations join Needs you one at a time. */
  pilesLater(accountId: string) {
    pilesLaterSignal.set({ ...untracked(() => pilesLaterSignal()), [accountId]: true });
  },

  /** The new senders waiting to be screened in a mailbox, unless left for later. */
  screening(accountId: string): Conversation[] {
    if (screenLaterSignal()[accountId]) return [];
    return queueOf(accountId).conversations.filter((c) => c.screen === true);
  },
  /** Leaves this mailbox's new senders for later: they join the queue as they are. */
  screenLater(accountId: string) {
    screenLaterSignal.set({ ...untracked(() => screenLaterSignal()), [accountId]: true });
  },
  /**
   * The Screener's answer for a new sender. Yes lets them in; Client does too
   * and adds them to the client list; Digest and No file their conversations
   * here now and set the rule for the rest of their mail; one Undo takes it all back.
   */
  screen(conversation: Conversation, answer: ScreenAnswer) {
    const accountId = untracked(() => accountIdSignal());
    const email = (conversation.from?.email ?? "").trim().toLowerCase();
    if (email === "") return;
    const rule = answer === "digest" ? "digest" : answer === "no" ? "noise" : "screened_in";
    const saved = call<{ prior: string | null }>("triage.rule", { pattern: email, rule }).then(
      (reply) => ({ pattern: email, prior: reply.prior ?? null }),
      (error) => {
        toast({ kind: "error", title: "The Screener's answer was not saved", description: message(error) });
        return undefined;
      },
    );
    if (answer === "yes" || answer === "client") {
      screened(email);
      if (answer === "client") void triage.markClient(conversation, true);
      void saved.then(() => { if (untracked(() => rulesSignal()).state !== "idle") void loadRules(); });
      return;
    }
    const theirs = untracked(() => queueOf(accountId)).conversations.filter((c) => covers(email, c.from?.email));
    const group = ++groupSerial;
    theirs.forEach((c, i) => decideOn(accountId, c, answer === "digest" ? "digest" : "noise", undefined, i === 0 ? saved : undefined, group));
  },

  /** Every sender rule, read the first time they are asked for. */
  rules() {
    const found = rulesSignal();
    if (found.state === "idle") untracked(() => void loadRules());
    return found;
  },
  async removeRule(pattern: string) {
    try {
      await call("triage.rule", { pattern, rule: null });
    } catch (error) {
      toast({ kind: "error", title: "The rule was not removed", description: message(error) });
    }
    await loadRules();
  },

  /** The invitation the conversation's newest message carries, read the first time it is asked for. */
  invitation(conversation: Conversation): Invitation | null {
    const accountId = accountIdSignal();
    const key = `${accountId}\n${conversation.latestId}`;
    const found = invitationsSignal()[key];
    if (!found) untracked(() => void loadInvitation(accountId, conversation.latestId));
    return found?.invitation ?? null;
  },
  answering: (conversation: Conversation) => answeringSignal() === draftKey(accountIdSignal(), conversation),
  /**
   * Answers the invitation in front through Outlook's calendar (the organiser
   * gets Outlook's own response), then archives the conversation.
   */
  async respond(response: Response) {
    const accountId = untracked(() => accountIdSignal());
    const conversation = untracked(() => triage.current());
    if (!conversation || untracked(() => answeringSignal()) !== "") return;
    const key = draftKey(accountId, conversation);
    answeringSignal.set(key);
    try {
      await call("m365.respond", { accountId, messageId: conversation.latestId, response });
    } catch (error) {
      answeringSignal.set("");
      toast({ kind: "error", title: "Your answer did not reach the calendar", description: message(error) });
      return;
    }
    answeringSignal.set("");
    // Still in front: nothing else has moved the run on while the answer went.
    if (untracked(() => triage.current())?.threadId === conversation.threadId) triage.decide("invite");
  },

  /**
   * The suggestion to show: OpenAI's reading, else learning's when it is sure,
   * else the TLDR's; null when there is none.
   */
  suggested(conversation: Conversation): Suggestion | null {
    const own = conversation.suggestion ?? null;
    if (own?.by === "openai") return own;
    if (own && (own.confidence ?? 0) >= SURE) return { ...own, by: "model" };
    const brief = briefOf(accountIdSignal(), conversation.threadId)?.brief;
    if (brief && brief.decision) {
      return { decision: brief.decision, confidence: null, score: 0, reason: brief.why, by: "tldr" };
    }
    return null;
  },

  /** The conversation's TLDR and reply suggestions, once asked for. */
  brief(conversation: Conversation): BriefState | null {
    return briefOf(accountIdSignal(), conversation.threadId);
  },
  /** Asks for the conversation's TLDR and suggestions: ready already when it was read ahead. */
  requestBrief(conversation: Conversation) {
    requestBrief(untracked(() => accountIdSignal()), conversation.threadId, conversation.latestId);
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
  /** The follow-up a reply being written implies, read by the commitment ledger; null when it
   * promises or asks nothing, or cannot be read. */
  async draftCommitment(text: string, to: string[], subject: string): Promise<{ kind: FollowUp["kind"]; due: string | null; what: string } | null> {
    try {
      const answer = await call<{ kind: FollowUp["kind"] | null; due: string | null; what: string | null }>("triage.draftCommitment", {
        accountId: untracked(() => accountIdSignal()), text, subject, to: to.map((email) => ({ email })),
      });
      return answer?.kind ? { kind: answer.kind, due: answer.due ?? null, what: answer.what ?? "" } : null;
    } catch {
      return null;
    }
  },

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
    const last = steps[steps.length - 1];
    if (!last) return;
    let from = steps.length - 1;
    while (last.group !== undefined && from > 0 && steps[from - 1].group === last.group) from -= 1;
    undoSignal.set(steps.slice(0, from));
    await Promise.all(steps.slice(from).reverse().map((step) => undoStep(step)));
  },
};

async function undoStep(step: Step) {
  {
    if (step.kind === "reply") {
      // Only the outbox can take a reply back, and only within its undo window.
      if (step.sendId && undoInlineReply(step.accountId, step.sendId)) returned(step.sendId, "cancelled");
      else toast({ kind: "info", title: "That reply has already gone", description: "A sent reply cannot be called back." });
      return;
    }
    putBack(step);
    if (step.kind === "skip") return;
    if (step.kind === "invite") {
      toast({ kind: "info", title: "Your answer to the invitation stays sent", description: "The conversation is back in the Inbox." });
    }
    if (step.rule) {
      void call("triage.rule", { pattern: step.rule.pattern, rule: step.rule.prior }).then(
        () => { if (untracked(() => rulesSignal()).state !== "idle") void loadRules(); },
        (error) => toast({ kind: "error", title: "The rule was not taken back", description: message(error) }),
      );
    }
    const ids = await step.decisionIds;
    if (ids.length === 0) return;
    try {
      const answer = await outlook(step.accountId, () => call<{ failedIds: string[]; error?: string | null }>("triage.undo", {
        accountId: step.accountId, decisionIds: ids,
      }));
      if ((answer.failedIds?.length ?? 0) > 0) {
        toast({ kind: "error", title: "Undo did not reach Outlook for every message", description: answer.error ?? "" });
      }
    } catch (error) {
      toast({ kind: "error", title: "Undo did not reach Outlook", description: message(error) });
    }
  }
}

function draftKey(accountId: string, conversation: Conversation): string {
  return `${accountId}\n${conversation.threadId}`;
}

async function loadInvitation(accountId: string, messageId: string) {
  const key = `${accountId}\n${messageId}`;
  invitationsSignal.set({ ...untracked(() => invitationsSignal()), [key]: { state: "loading", invitation: null } });
  let invitation: Invitation | null = null;
  try {
    invitation = (await call<{ invitation: Invitation | null }>("m365.invitation", { accountId, messageId })).invitation ?? null;
  } catch {
    // Not knowing is the same as no invitation: the other decisions are all still there.
  }
  invitationsSignal.set({ ...untracked(() => invitationsSignal()), [key]: { state: "ready", invitation } });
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
