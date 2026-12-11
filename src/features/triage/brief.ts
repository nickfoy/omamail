// The TLDR and reply suggestions for a conversation, read by OpenAI in the
// backend ahead of you (`triage.briefsAhead`) and kept in the Triage store by
// the conversation's newest message, so most are ready before you reach them.
//
// The answer is text for the owner: the ask and what changed are shown, a
// suggestion only fills the reply editor. Recipients, the account and sending
// stay with Triage's own reply, never with the model.
import { signal, untracked } from "nsh";
import { call } from "../../backend/client";

export interface Brief {
  /** One line: what the sender wants from you, or "FYI". */
  ask: string;
  /** One line: what is new since the earlier messages, or "". */
  changed: string;
  /** Up to three reply bodies, plain text, for the editor. */
  replies: string[];
  /** OpenAI's judgment of the decision, and why, for when nothing surer suggests one. */
  decision: string;
  why: string;
}

export interface BriefState {
  state: "loading" | "ready" | "error" | "off";
  brief: Brief | null;
  /** The newest message it was read for: a newer one in the conversation is read again. */
  messageId: string;
}

const POLL_MS = 700;
const WAIT_MS = 120_000;

const briefs = signal<Record<string, BriefState>>({});

function key(accountId: string, threadId: string): string {
  return `${accountId}\n${threadId}`;
}

function set(id: string, state: BriefState) {
  briefs.set({ ...untracked(() => briefs()), [id]: state });
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function run(id: string, accountId: string, messageId: string) {
  const until = Date.now() + WAIT_MS;
  for (;;) {
    // A newer message took its place while this one was read.
    if (untracked(() => briefs())[id]?.messageId !== messageId) return;
    try {
      const answer = await call<{ state: string; brief: Brief | null }>("triage.brief", { accountId, messageId });
      if (answer.state === "ready" && answer.brief) {
        set(id, { state: "ready", brief: answer.brief, messageId });
        return;
      }
      if (answer.state === "off" || answer.state === "error") {
        set(id, { state: answer.state, brief: null, messageId });
        return;
      }
    } catch {
      set(id, { state: "error", brief: null, messageId });
      return;
    }
    if (Date.now() > until) {
      set(id, { state: "error", brief: null, messageId });
      return;
    }
    await sleep(POLL_MS);
  }
}

/** The brief for a conversation, if one has been asked for. */
export function briefOf(accountId: string, threadId: string): BriefState | null {
  return briefs()[key(accountId, threadId)] ?? null;
}

/** Asks for a conversation's brief once per newest message; later asks answer from what is there. */
export function requestBrief(accountId: string, threadId: string, messageId: string) {
  const id = key(accountId, threadId);
  if (untracked(() => briefs())[id]?.messageId === messageId) return;
  set(id, { state: "loading", brief: null, messageId });
  void run(id, accountId, messageId);
}

/** Names a mailbox's queue, in the order it is shown, for the backend to read ahead. */
export function readAhead(accountId: string, messageIds: string[]) {
  if (messageIds.length === 0) return;
  void call("triage.briefsAhead", { accountId, messageIds }).catch(() => undefined);
}
