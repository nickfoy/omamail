// Triage's state: one queue per Microsoft 365 mailbox, the conversation in
// front, and the run's undo stack (docs/TRIAGE.md, "The Triage screen").
// The backend owns the rules: `triage.queue` says what is waiting and the
// deadline choices, `triage.decide` changes the mailbox and records the
// decision, `triage.undo` puts it back. A decision leaves the screen at once
// and its request follows; a refused one comes back where it was.
import { batch, signal, untracked } from "nsh";
import { app, type AccountRef } from "../../app/store";
import { call } from "../../backend/client";
import * as Html from "../../mail/message/html";
import { toast } from "../../ui";

export type Decision = "noise" | "act" | "watch" | "travel";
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

interface Step {
  accountId: string;
  conversation: Conversation;
  at: number;
  kind: "skip" | Decision;
  /** The decision's rows, once the backend has answered. */
  decisionIds: Promise<number[]>;
}

/** A conversation's newest message, as the reader's backend renders it. */
export interface MessageBody {
  state: "loading" | "ready" | "error";
  /** Reading mode: the message rebuilt as plain structure, "" when it has none. */
  html: string;
  /** The text, when there is no reading-mode document. */
  text: string;
  /** The text was made from HTML (picture markers are pictures). */
  fromHtml: boolean;
}

const EMPTY: Queue = { state: "loading", error: "", conversations: [], complete: true, deadlines: [], at: 0 };

const queues = signal<Record<string, Queue>>({});
const accountIdSignal = signal("");
const orderSignal = signal<Order>("newest");
const undoSignal = signal<Step[]>([]);
const bodies = signal<Record<string, MessageBody>>({});
let bodySerial = 0;
/** Bodies kept: the ones on screen and just ahead are what matter. */
const BODIES_KEPT = 40;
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

async function load(accountId: string) {
  patch(accountId, { state: "loading", error: "" });
  try {
    const answer = await call<{ conversations: Conversation[]; complete: boolean; deadlines: Deadline[] }>(
      "triage.queue",
      { accountId, order: untracked(() => orderSignal()) },
    );
    patch(accountId, {
      state: "ready",
      conversations: answer.conversations ?? [],
      complete: answer.complete !== false,
      deadlines: answer.deadlines ?? [],
      at: 0,
    });
  } catch (error) {
    patch(accountId, { state: "error", error: message(error) });
  }
}

const bodyKey = (accountId: string, id: string) => `${accountId}\n${id}`;

function setBody(key: string, body: MessageBody) {
  const all = { ...untracked(() => bodies()), [key]: body };
  const keys = Object.keys(all);
  for (const old of keys.slice(0, Math.max(0, keys.length - BODIES_KEPT))) delete all[old];
  bodies.set(all);
}

/** Reads a message for Triage: remote pictures stay blocked, and reading it
 * does not mark it read (only a decision changes the mailbox). */
async function loadBody(accountId: string, id: string) {
  const key = bodyKey(accountId, id);
  const known = untracked(() => bodies()[key]);
  if (known && known.state !== "error") return;
  setBody(key, { state: "loading", html: "", text: "", fromHtml: false });
  try {
    const resource = await call<any>("reader.open", {
      accountId, id, requestId: `triage-${++bodySerial}`, cacheOnly: false, now: Date.now(),
      options: { allowRemoteImages: false, remoteImageData: null, withReader: true, maxImages: 0, keepColors: false },
    });
    if (!resource?.nativeContent) throw new Error("Could not open that message");
    const render = resource.nativeRender ?? {};
    const reading = render.reader && render.reader.empty !== true ? render.reader.document ?? null : null;
    const decoded = resource.nativeContent.body ?? {};
    setBody(key, {
      state: "ready",
      html: reading ? Html.toHtml(reading, { linkImages: false, alts: Html.imageAlts(render.document ?? null) }) : "",
      text: String(render.plainText?.text ?? decoded.text ?? ""),
      fromHtml: !!render.plainText || decoded.source === "html",
    });
  } catch {
    setBody(key, { state: "error", html: "", text: "", fromHtml: false });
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
  /** The newest message of the conversation in front, loading it (and the next
   * one's, so moving on does not wait) when it is not here yet. */
  body(conversation: Conversation): MessageBody {
    const accountId = accountIdSignal();
    const key = bodyKey(accountId, conversation.latestId);
    const found = bodies()[key];
    untracked(() => {
      if (!found) void loadBody(accountId, conversation.latestId);
      const q = queueOf(accountId);
      const next = q.conversations[q.conversations.indexOf(conversation) + 1];
      if (next && !bodies()[bodyKey(accountId, next.latestId)]) void loadBody(accountId, next.latestId);
    });
    return found ?? { state: "loading", html: "", text: "", fromHtml: false };
  },
  retryBody(conversation: Conversation) {
    void loadBody(untracked(() => accountIdSignal()), conversation.latestId);
  },

  /** Starts a run: every mailbox's queue, the first one with mail in front. */
  async start() {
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

  /** Applies a decision to the conversation in front; `due` is Act's deadline. */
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

  /** Takes back the run's last step: the mailbox is put back as it was and the
   * conversation returns to the front of its queue. */
  async undo() {
    const steps = untracked(() => undoSignal());
    const step = steps[steps.length - 1];
    if (!step) return;
    undoSignal.set(steps.slice(0, -1));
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

function putBack(step: Step) {
  batch(() => {
    const q = untracked(() => queueOf(step.accountId));
    patch(step.accountId, { conversations: insert(q.conversations, step.at, step.conversation), at: step.at });
    accountIdSignal.set(step.accountId);
  });
}
