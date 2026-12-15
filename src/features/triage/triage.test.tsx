// Triage on a stand-in backend: the page opens from the sidebar with one tab
// per Outlook mailbox, a decision sends `triage.decide` for every queued
// message of the conversation in front and moves on, the newest message shows
// in full, Act asks for its
// deadline in place of the decision row, Skip sends nothing, and Undo sends
// `triage.undo` with the decision's rows and brings the conversation back.
import { expect, open, test } from "nsh/test";

const ACCOUNTS = [
  { email: "me@contoso.com", provider: "m365", label: "Contoso" },
  { email: "me@fabrikam.com", provider: "m365", label: "Fabrikam" },
];

const DEADLINES = [
  { id: "today", label: "Today", date: "2026-12-07", due: "2026-12-07T17:00:00Z" },
  { id: "tomorrow", label: "Tomorrow", date: "2026-12-08", due: "2026-12-08T17:00:00Z" },
];

function conversation(n: number, ids: string[]) {
  return {
    threadId: `t${n}`, ids, latestId: ids[0], subject: `Subject ${n}`, snippet: `Snippet ${n}`,
    from: { name: `Sender ${n}`, email: `s${n}@example.com` }, date: new Date().toISOString(),
    count: ids.length, unread: true,
  };
}

type Options = {
  delivered?: boolean; ruled?: boolean; list?: boolean; invite?: boolean; screen?: boolean; ai?: boolean;
  /** Conversation 10 was answered from Outlook; `fails`: filing it does not reach Outlook. */
  answered?: "files" | "fails";
  /** Conversations 6 to 8 are from conversation 3's new sender too. */
  sameSender?: boolean;
  /** Learning's suggestion for the first conversation, and how sure it is. */
  suggest?: number;
  /** Conversations 2 and 4 wait in the Noise pile. */
  piles?: boolean;
  /** OpenAI read conversation 1 as an order; conversation 3 is still being read. */
  openai?: boolean;
  /** What the commitment ledger reads in a reply being written. */
  draft?: { kind: "owe" | "waiting"; due: string | null; what: string };
};

const PILED = { decision: "noise", confidence: 0.85, score: 0.9, reason: "9 of 10 from this sender went unread or to Noise" };

const REPLAY = { total: 50, samples: 400, byConfidence: [[75, 10, 2], [93, 30, 1], [99, 5, 0]] };

const DIGEST = {
  id: 7, builtAt: "2026-12-05T17:30:00Z", opened: false, votes: [],
  body: {
    minutes: 4,
    sources: [{ name: "The Batch", email: "batch@news.example", accountId: "m365:me@contoso.com", messageId: "d1", subject: "Issue 1" }],
    topics: [{ name: "AI", stories: [{ title: "A model ships", summary: "It does things.", from: [0], links: ["https://news.example/a"] }] }],
  },
};

function backend(calls: { method: string; params: any }[], options: Options = {}) {
  let keyed = false;
  return {
    "omamail-native": {
      "Backend.request": (method: string, params: any) => {
        calls.push({ method, params });
        switch (method) {
          case "accounts.read":
            return { result: { revision: "r1", registry: { version: 1, accounts: ACCOUNTS, activeId: "" } } };
          case "triage.queue": {
            const list = params.accountId === "m365:me@contoso.com"
              ? [{ ...conversation(1, ["a1", "a2"]), client: params.order === "priority", oldest: new Date(Date.now() - 26 * 3_600_000).toISOString(),
                clock: params.order === "priority" ? { since: new Date(Date.now() - 26 * 3_600_000).toISOString(), hours: 9.6, over: true } : null,
                  suggestion: options.suggest === undefined ? null
                    : { decision: "noise", confidence: options.suggest, score: 0.99, reason: "14 of 15 from this sender went unread or to Noise" } },
                { ...conversation(2, ["b1"]), ...(options.piles ? { band: "pile", suggestion: PILED } : {}) },
                { ...conversation(3, ["c1"]), screen: options.screen === true, ...(options.openai ? { reading: true } : {}) },
                ...(options.sameSender ? [6, 7, 8].map((n) => ({ ...conversation(n, [`f${n}`]), from: { name: "Sender 3", email: "S3@example.com" }, screen: true })) : []),
                ...(options.piles ? [{ ...conversation(4, ["d1"]), band: "pile", suggestion: PILED },
                  { ...conversation(5, ["e1"]), band: "pile", suggestion: { ...PILED, decision: "finance" } }] : [])]
              : [];
            const ruled = options.ruled && params.accountId === "m365:me@contoso.com"
              ? [{ ...conversation(8, ["r1"]), rule: "finance" }, { ...conversation(9, ["r2", "r3"]), rule: "noise" }]
              : [];
            if (options.openai && list.length > 0) {
              (list as any[])[0] = { ...list[0], suggestion: { decision: "order", confidence: 0.93, score: 0, reason: "", by: "openai" },
                learned: { decision: "noise", confidence: 0.8, score: 0.9, reason: "8 of 10 went unread" } };
            }
            const reading = list.filter((c: any) => c.reading === true).length;
            const answered = options.answered && params.accountId === "m365:me@contoso.com" ? [conversation(10, ["x1"])] : [];
            return { result: { total: list.length, complete: true, conversations: list, ruled, answered, deadlines: DEADLINES, reading, classifierError: null } };
          }
          case "triage.decide":
            if (options.answered === "fails" && params.threadId === "t10") {
              return { result: { decisionIds: [], succeededIds: [], failedIds: params.ids, error: "m365_unavailable" } };
            }
            return { result: { decisionIds: params.ids.map((_: string, i: number) => 10 + i), succeededIds: params.ids, failedIds: [], error: null } };
          case "reader.open":
            return { result: {
              nativeContent: { body: { text: `The whole of message ${params.id}, well past any preview.`, source: "text" }, attachments: [] },
              nativeRender: {},
              headers: options.list ? [
                { name: "List-Unsubscribe", value: "<https://lists.example.com/u/1>" },
                { name: "List-Unsubscribe-Post", value: "List-Unsubscribe=One-Click" },
              ] : [],
              nativeSummary: {
                id: params.id, threadId: "t1", subject: "Subject 1", messageId: "<orig@example.com>",
                from: { name: "Sender 1", email: "s1@example.com" }, to: [{ email: "me@contoso.com" }], cc: [{ email: "ann@example.com" }],
              },
            } };
          case "message.composeText":
            return { result: { body: "\n\n-- \nMe\n\n> quoted", quote: "> quoted", replySubject: "Re: Subject 1" } };
          case "message.compose":
            return { result: { raw: "UkFX", draftId: "" } };
          case "outbox.enqueue": {
            const entry = { id: params.sendId, state: options.delivered ? "sent" : "queued", queuedAt: Date.now(), dueAt: Date.now() + 10_000 };
            return { result: { snapshot: { accountId: params.accountId, revision: 1, entries: [entry] } } };
          }
          case "outbox.undo":
            return { result: { snapshot: { accountId: params.accountId, revision: 2, entries: [{ id: params.sendId, state: "cancelled" }] }, id: params.sendId } };
          case "outbox.snapshot":
            return { result: { accountId: params.accountId, entries: [] } };
          case "triage.conversation":
            return { result: { messages: params.threadId === "t1" ? [
              { id: "e1", folder: "inbox", date: "2026-12-01T10:00:00.000Z", from: { name: "Sender 1", email: "s1@example.com" }, subject: "Subject 1", snippet: "First ask", unread: false },
              { id: "e2", folder: "sent", date: "2026-12-02T10:00:00.000Z", from: { name: "", email: "me@contoso.com" }, subject: "Re: Subject 1", snippet: "My answer", unread: false },
              { id: "a1", folder: "inbox", date: new Date().toISOString(), from: { name: "Sender 1", email: "s1@example.com" }, subject: "Subject 1", snippet: "Snippet 1", unread: true },
            ] : [] } };
          case "triage.replied":
            return { result: { succeededIds: params.ids, failedIds: [], decisionIds: [20], sentId: "sent-1", followUp: params.followUp ? "set" : "none", error: null } };
          case "m365.invitation":
            return { result: { invitation: options.invite && params.messageId === "a1" ? {
              subject: "Quarterly review", start: "2099-01-09T15:00:00Z", end: "2099-01-09T16:00:00Z", allDay: false,
              location: "Room 4", organizer: { name: "Ann", email: "ann@example.org" }, response: "none", cancelled: false,
              clashes: [{ subject: "Standup", start: "2099-01-09T15:30:00Z", end: "2099-01-09T15:45:00Z" }],
            } : null } };
          case "m365.respond":
            return { result: { response: params.response } };
          case "triage.briefsAhead":
            return { result: { configured: options.ai === true } };
          case "triage.brief": {
            if (!options.ai) return { result: { state: "off", brief: null } };
            // Read on the second ask, as when OpenAI is still reading it.
            const asked = calls.filter((c) => c.method === "triage.brief" && c.params.messageId === params.messageId).length;
            return { result: asked < 2 ? { state: "reading", brief: null } : { state: "ready", brief: {
              ask: "Wants the revised quote by Friday", changed: "She accepted the 3-year term",
              replies: ["Yes, Friday works.", "Not this week, sorry."], decision: "finance", why: "A statement with nothing to do",
            } } };
          }
          case "triage.clientSuggestions":
            return { result: { suggestions: [{ key: "globex.example", replied: 4, threads: 5 }, { key: "acme.example", replied: 9, threads: 9 }] } };
          case "triage.rule":
            return { result: { pattern: params.pattern, rule: params.rule, prior: null } };
          case "triage.client":
            return { result: { key: params.key ?? String(params.sender).split("@")[1], client: params.client, prior: false } };
          case "triage.clients":
            return { result: { clients: [{ key: "acme.example", name: "" }] } };
          case "triage.rules":
            return { result: { rules: [{ pattern: "@shop.example", rule: "order" }] } };
          case "public.unsubscribe":
            return { result: { status: 200 } };
          case "triage.classifier":
            return { result: { configured: keyed, model: "gpt-6-luna", classified: keyed ? 12 : 0, reading: 0, error: null,
              defaultRules: "- GitHub notifications are noise." } };
          case "triage.classifierReread":
            return { result: { forgotten: 3 } };
          case "triage.setClassifierKey":
            if (params.key === "sk-refused-key-000000000") return { result: { saved: false, error: "OpenAI refused the key" } };
            keyed = true;
            return { result: { saved: true, error: null } };
          case "triage.rebands":
            return { result: { conversations: [], reading: 0, classifierError: null } };
          case "triage.automation":
            return { result: { days: 30, decisions: [
              { decision: "noise", automatic: false, autoAt: 0.92, pileAt: 0.7, paused: false, week: { filed: 0, undone: 0 }, replay: REPLAY },
              { decision: "watch", automatic: false, autoAt: 0.9, pileAt: 0.7, paused: false, week: { filed: 0, undone: 0 }, replay: { total: 0, samples: 3, byConfidence: [] } },
            ] } };
          case "triage.setAutomation":
            return { result: params };
          case "triage.automated":
            return { result: { days: 7, conversations: [{
              accountId: "m365:me@contoso.com", threadId: "f1", decision: "noise", source: "auto", confidence: 0.97,
              decidedAt: new Date().toISOString(), subject: "Weekly deals", from: { name: "Shop", email: "deals@shop.example" },
              decisionIds: [31, 32], undone: false,
            }] } };
          case "triage.orders":
            return { result: { orders: [
              { accountId: "m365:me@contoso.com", threadId: "o1", messageIds: ["o1", "o2"], merchant: "Amazon", orderNo: "203-1", status: "shipped",
                carrier: "UPS", tracking: "1Z999", amount: "$24.10", expected: "2026-12-09", date: new Date().toISOString(), subject: "Shipped", business: null },
              { accountId: "m365:me@contoso.com", threadId: "o3", messageIds: ["o3"], merchant: "Uber", orderNo: "", status: "receipt",
                carrier: "", tracking: "", amount: "$18.00", expected: null, date: "2026-10-01T10:00:00Z", subject: "Your trip receipt", business: null },
            ] } };
          case "triage.business":
            return { result: { business: params.business } };
          case "triage.digests":
            return { result: { digests: [DIGEST], interest: {} } };
          case "triage.digestVote":
            return { result: params };
          case "triage.digestOpened":
            return { result: params };
          case "triage.undo":
            return { result: { succeededIds: ["a1", "a2"], failedIds: [], error: null } };
          case "triage.followUps":
            return { result: {
              open: [
                { id: "s1", threadId: "ts1", subject: "Quote for the venue", to: ["Ann Lee"], kind: "waiting", due: "2026-01-02T17:00:00Z", sentAt: "2025-12-30T10:00:00Z" },
                { id: "s2", threadId: "ts2", subject: "Contract draft", to: ["Bob"], kind: "owe", due: "2099-01-02T17:00:00Z", sentAt: "2026-12-05T10:00:00Z" },
              ],
              unset: [
                { id: "s3", threadId: "ts3", subject: "Lunch on Friday?", to: ["Cal"], kind: null, due: null, sentAt: "2026-12-06T09:00:00Z" },
                { id: "s5", threadId: "ts5", subject: "Booking", to: ["Eve"], kind: null, due: null, sentAt: "2026-12-06T10:00:00Z", suggestion: { kind: "owe", due: "2026-12-09T17:00:00Z", what: "Book the table" } },
              ],
              cleared: [{ id: "s4", threadId: "ts4", subject: "Invoice 42", to: ["Dee"], kind: "waiting", due: null, sentAt: null, reason: "They replied" }],
              deadlines: DEADLINES,
            } };
          case "triage.followUpSet":
            return { result: { succeededIds: [params.id], failedIds: [], decisionIds: [77], error: null } };
          case "triage.commitments":
            return { result: {
              open: [
                { id: 1, threadId: "tc1", messageId: "c1", direction: "owe", who: "Ann Lee", what: "Send the revised quote", due: "2026-01-02T17:00:00Z", subject: "Quote", sourceDate: "2025-12-30T10:00:00Z", status: "open", answered: false },
                { id: 2, threadId: "tc2", messageId: "c2", direction: "waiting", who: "Bob", what: "Confirm the venue", due: "2099-01-02T17:00:00Z", subject: "Venue", sourceDate: "2026-12-05T10:00:00Z", status: "open", answered: true },
                { id: 3, threadId: "tc3", messageId: "c3", direction: "owe", who: "Cal", what: "Call back about the lease", due: null, subject: "Lease", sourceDate: "2026-12-06T10:00:00Z", status: "open", answered: false },
              ],
              done: [{ id: 4, threadId: "tc4", messageId: "c4", direction: "waiting", who: "Dee", what: "Sign the contract", due: null, subject: "Contract", sourceDate: null, status: "done", answered: false }],
              deadlines: DEADLINES,
              reading: { configured: true, pending: 3, error: null },
            } };
          case "triage.commitmentSet":
            return { result: { commitment: {}, prior: { status: "open", due: params.id === 1 ? "2026-01-02T17:00:00Z" : null } } };
          case "triage.draftCommitment":
            return { result: options.draft ?? { kind: null, due: null, what: null } };
          default:
            return { result: null };
        }
      },
      "Backend.nextEvent": () => null,
      "Backend.shutdown": () => undefined,
      "Backend.os": () => "linux",
      "Backend.readConfig": (name: string) => (name === "analytics.json" ? "false" : null),
      "Backend.writeConfig": (name: string, text: string) => {
        // The backend's allowlist (core/src/platform/app_config.rs): any other name is refused.
        if (!["credentials.json", "window.json", "calendars.json", "analytics.json", "triage.json"].includes(name)) {
          throw new Error("config_name_refused");
        }
        calls.push({ method: "Backend.writeConfig", params: { name, text } });
      },
    },
  };
}

async function start(options: Options = {}, first = "text:Subject 1") {
  const calls: { method: string; params: any }[] = [];
  const app = await open("../../../App.tsx", { modules: backend(calls, options), width: 1280, height: 820, platform: "linux" });
  await app.waitFor("id:sidebar-triage");
  await app.press("id:sidebar-triage");
  await app.waitFor(first);
  return { app, calls };
}

// nsh/test waits on the screen; a decision is let past the double-press guard first.
const settle = () => new Promise((resolve) => setTimeout(resolve, 300));

test("triage opens with a tab per Outlook mailbox and the newest conversation in front", async () => {
  const { app, calls } = await start();
  expect(app.shows("id:triage-tab-contoso.com")).toBe(true);
  expect(app.shows("id:triage-tab-fabrikam.com")).toBe(true);
  // The newest message is read in full through the reader, without marking it read.
  await app.waitFor("text:The whole of message a1, well past any preview.");
  const read = calls.find((c) => c.method === "reader.open");
  expect(read?.params.accountId).toBe("m365:me@contoso.com");
  expect(calls.filter((c) => c.method === "m365.modify" || c.method === "triage.decide").map((c) => JSON.stringify(c))).toEqual([]);
  const queues = calls.filter((c) => c.method === "triage.queue").map((c) => c.params.accountId).sort();
  expect(queues).toEqual(["m365:me@contoso.com", "m365:me@fabrikam.com"]);
});

test("triage Noise decides every queued message of the conversation and moves on", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-noise");
  await app.waitFor("text:Subject 2");
  const decide = calls.find((c) => c.method === "triage.decide");
  expect(decide?.params).toEqual({ accountId: "m365:me@contoso.com", threadId: "t1", ids: ["a1", "a2"], decision: "noise" });
});

test("triage Done archives a conversation that needs nothing, apart from Noise", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-done");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("done");
});

test("triage Digest archives the conversation for the Digest and moves on", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-digest");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("digest");
});

test("triage Know archives the conversation to be saved to Hermes's memory", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-know");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("know");
});

test("triage Orders archives the conversation for Orders & Receipts", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-order");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("order");
});

test("triage Finance files the conversation, and Bill asks when to pay it", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-finance");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("finance");
  await settle();
  await app.press("id:triage-bill");
  await app.waitFor("text:Pay by");
  await app.press("id:triage-due-tomorrow");
  await app.waitFor("text:Subject 3");
  const bill = calls.filter((c) => c.method === "triage.decide")[1]?.params;
  expect(bill.decision).toBe("bill");
  expect(bill.due).toBe("2026-12-08T17:00:00Z");
});

test("triage Act asks for the deadline in place of the decision row", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-act");
  await app.waitFor("id:triage-due-tomorrow");
  expect(app.shows("id:triage-noise")).toBe(false);
  await app.press("id:triage-due-tomorrow");
  await app.waitFor("text:Subject 2");
  const decide = calls.find((c) => c.method === "triage.decide");
  expect(decide?.params.decision).toBe("act");
  expect(decide?.params.due).toBe("2026-12-08T17:00:00Z");
});

test("triage Skip sends nothing and Undo brings a decided conversation back", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-skip");
  await app.waitFor("text:Subject 2");
  expect(calls.some((c) => c.method === "triage.decide")).toBe(false);
  await settle();
  await app.press("id:triage-watch");
  await app.waitFor("text:Subject 3");
  await app.press("id:triage-undo");
  await app.waitFor("text:Subject 2");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.undo"));
  expect(calls.find((c) => c.method === "triage.undo")?.params).toEqual({ accountId: "m365:me@contoso.com", decisionIds: [10] });
});

async function writeReply(app: Awaited<ReturnType<typeof open>>) {
  await app.waitFor("text:The whole of message a1, well past any preview.");
  await app.press("id:triage-reply-open");
  await app.waitFor("text:To s1@example.com");
  await app.type("id:triage-reply-text", "Thanks, Friday works.");
}

test("triage Reply sends through the outbox, then files the conversation with its follow-up", async () => {
  const { app, calls } = await start({ delivered: true });
  await writeReply(app);
  await app.press("id:triage-send");
  await app.waitFor("text:Subject 2");
  const composed = calls.find((c) => c.method === "message.compose")?.params.fields;
  expect(composed.to).toBe("s1@example.com");
  expect(composed.subject).toBe("Re: Subject 1");
  expect(composed.inReplyTo).toBe("<orig@example.com>");
  expect(composed.body.startsWith("Thanks, Friday works.\n\n-- \nMe")).toBe(true);
  expect(String(composed.messageId)).toMatch(/^<[a-z0-9]+\.triage@contoso\.com>$/);
  expect(calls.some((c) => c.method === "outbox.enqueue")).toBe(true);
  await app.waitUntil(() => calls.some((c) => c.method === "triage.replied"));
  const replied = calls.find((c) => c.method === "triage.replied")!.params;
  expect(replied.ids).toEqual(["a1", "a2"]);
  expect(replied.messageId).toBe(composed.messageId);
  expect(replied.followUp.kind).toBe("waiting");
  // Nothing was decided, drafted or archived by any other path.
  expect(calls.some((c) => c.method === "triage.decide" || c.method.endsWith("saveDraft"))).toBe(false);
});

test("triage Reply can owe a follow-up due today", async () => {
  const { app, calls } = await start({ delivered: true });
  await writeReply(app);
  await app.press("id:triage-follow-up");
  await app.press("text:I owe them");
  await app.press("id:triage-follow-today");
  await app.press("id:triage-send");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.replied"));
  expect(calls.find((c) => c.method === "triage.replied")!.params.followUp).toEqual({ kind: "owe", due: "2026-12-07T17:00:00Z" });
});

test("triage Reply takes its follow-up from the promise in the reply, read after a pause", async () => {
  const { app, calls } = await start({ delivered: true, draft: { kind: "owe", due: "2026-12-08T17:00:00Z", what: "Send the quote" } });
  await writeReply(app);
  await app.waitFor("text:Follow-up read from your reply: Send the quote");
  expect(calls.find((c) => c.method === "triage.draftCommitment")!.params).toMatchObject({
    accountId: "m365:me@contoso.com", text: "Thanks, Friday works.", to: [{ email: "s1@example.com" }],
  });
  await app.press("id:triage-send");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.replied"));
  expect(calls.find((c) => c.method === "triage.replied")!.params.followUp).toEqual({ kind: "owe", due: "2026-12-08T17:00:00Z" });
});

test("triage Reply keeps the follow-up you chose over what the ledger reads", async () => {
  const { app, calls } = await start({ delivered: true, draft: { kind: "owe", due: "2026-12-08T17:00:00Z", what: "Send the quote" } });
  await writeReply(app);
  await app.press("id:triage-follow-up");
  await app.press("id:triage-follow-today");
  await new Promise((resolve) => setTimeout(resolve, 2000));
  expect(app.shows("id:triage-follow-from-draft")).toBe(false);
  await app.press("id:triage-send");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.replied"));
  expect(calls.find((c) => c.method === "triage.replied")!.params.followUp).toEqual({ kind: "waiting", due: "2026-12-07T17:00:00Z" });
});

test("triage Reply all copies the other recipients", async () => {
  const { app, calls } = await start({ delivered: true });
  await writeReply(app);
  await app.press("text:Reply all");
  await app.waitFor("text:To s1@example.com · Cc ann@example.com");
  await app.press("id:triage-send-plain");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.replied"));
  expect(calls.find((c) => c.method === "message.compose")?.params.fields.cc).toBe("ann@example.com");
  expect(calls.find((c) => c.method === "triage.replied")!.params.followUp).toBe(undefined);
});

test("triage Undo takes a queued reply back and nothing is filed", async () => {
  const { app, calls } = await start();
  await writeReply(app);
  await app.press("id:triage-send");
  await app.waitFor("text:Subject 2");
  await settle();
  await app.press("id:triage-undo");
  await app.waitUntil(() => calls.some((c) => c.method === "outbox.undo"));
  await app.waitFor("text:Subject 1");
  expect(calls.some((c) => c.method === "triage.replied")).toBe(false);
});

test("triage shows a conversation's earlier messages and opens one in the reader", async () => {
  const { app, calls } = await start();
  await app.waitFor("text:Show 2 earlier messages");
  await app.press("id:triage-earlier-toggle");
  await app.waitFor("text:My answer");
  expect(app.shows("text:You")).toBe(true);
  await app.press("id:triage-earlier-e1");
  await app.waitFor("text:The whole of message e1, well past any preview.");
  await app.press("id:triage-newest");
  await app.waitFor("text:The whole of message a1, well past any preview.");
  expect(calls.filter((c) => c.method === "reader.open").some((c) => c.params.id === "e1")).toBe(true);
});

test("triage files ruled conversations without asking and can take them all back", async () => {
  const { app, calls } = await start({ ruled: true });
  await app.waitFor("text:Filed by your rules: 2");
  const filed = calls.filter((c) => c.method === "triage.decide").map((c) => c.params);
  expect(filed.map((p) => [p.threadId, p.decision, p.source])).toEqual([["t8", "finance", "rule"], ["t9", "noise", "rule"]]);
  expect(app.shows("text:Subject 1")).toBe(true);
  await app.press("id:triage-rule-run-undo");
  await app.waitFor("text:Subject 8");
  const undo = calls.find((c) => c.method === "triage.undo");
  expect(undo?.params.decisionIds).toEqual([10, 10, 11]);
});

test("triage files a conversation you already answered as a reply, without asking", async () => {
  const { app, calls } = await start({ answered: "files" });
  await app.waitFor("text:Subject 1");
  await settle();
  const filed = calls.filter((c) => c.method === "triage.decide").map((c) => c.params);
  expect(filed.map((p) => [p.threadId, p.ids, p.decision, p.source])).toEqual([["t10", ["x1"], "reply", "implicit"]]);
  expect(app.shows("text:contoso.com 3")).toBe(true);
});

test("triage keeps an answered conversation in the queue when filing it does not reach Outlook", async () => {
  const { app } = await start({ answered: "fails" });
  // Three waiting, and the one that could not be filed is back at the end.
  await app.waitFor("text:contoso.com 4");
});

test("triage Always saves a sender rule, files the conversation, and Undo takes both back", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-always");
  await app.waitFor("id:triage-always-row");
  await app.press("text:anyone at example.com");
  await app.press("id:triage-always-finance");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.rule")?.params).toEqual({ pattern: "@example.com", rule: "finance" });
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("finance");
  await settle();
  await app.press("id:triage-undo");
  await app.waitFor("text:Subject 1");
  await settle();
  const rules = calls.filter((c) => c.method === "triage.rule").map((c) => c.params);
  expect(rules[1]).toEqual({ pattern: "@example.com", rule: null });
});

test("triage Unsubscribe + Noise posts the list's one-click unsubscribe and adds Always Noise", async () => {
  const { app, calls } = await start({ list: true });
  await app.waitFor("id:triage-unsubscribe");
  await app.press("id:triage-unsubscribe");
  await app.waitFor("text:Subject 2");
  await settle();
  expect(calls.find((c) => c.method === "public.unsubscribe")?.params).toEqual({ url: "https://lists.example.com/u/1" });
  expect(calls.find((c) => c.method === "triage.rule")?.params).toEqual({ pattern: "s1@example.com", rule: "noise" });
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("noise");
});

test("triage lists the sender rules and removes one", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-settings");
  await app.waitFor("text:Anyone at shop.example");
  await app.press("id:triage-rule-remove-@shop.example");
  await settle();
  expect(calls.find((c) => c.method === "triage.rule")?.params).toEqual({ pattern: "@shop.example", rule: null });
  expect(app.shows("id:triage-unsubscribe")).toBe(false);
});

test("triage answers an invitation through the calendar, shows the clash, then archives it", async () => {
  const { app, calls } = await start({ invite: true });
  await app.waitFor("id:triage-accept");
  expect(app.shows("id:triage-clashes")).toBe(true);
  await app.press("id:triage-tentative");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "m365.respond")?.params).toEqual({
    accountId: "m365:me@contoso.com", messageId: "a1", response: "tentative",
  });
  expect(calls.find((c) => c.method === "triage.decide")?.params.decision).toBe("invite");
  // Mail that is not an invitation has no answer buttons.
  expect(app.shows("id:triage-accept")).toBe(false);
});

test("triage reads the queue in Priority order and shows how long a client has waited, in working hours", async () => {
  const { app, calls } = await start();
  expect(calls.find((c) => c.method === "triage.queue")?.params.order).toBe("priority");
  await app.waitFor("text:CLIENT · waiting 10 working hours · past one working day");
  await app.press("id:triage-mark-client");
  await app.waitFor("text:Mark as client");
  expect(calls.find((c) => c.method === "triage.client")?.params).toEqual({ sender: "s1@example.com", client: false });
  expect(app.shows("id:triage-client")).toBe(false);
});

test("triage lists the clients, adds one by hand and removes one", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-settings");
  await app.waitFor("id:triage-client-acme.example");
  await app.type("id:triage-client-add-text", "globex.example");
  await app.press("id:triage-client-add");
  await settle();
  await app.press("id:triage-client-remove-acme.example");
  await settle();
  const changes = calls.filter((c) => c.method === "triage.client").map((c) => c.params);
  expect(changes).toEqual([{ key: "globex.example", client: true }, { key: "acme.example", client: false }]);
});

async function screening(options: Options = {}) {
  const calls: { method: string; params: any }[] = [];
  const app = await open("../../../App.tsx", { modules: backend(calls, { screen: true, ...options }), width: 1280, height: 820, platform: "linux" });
  await app.waitFor("id:sidebar-triage");
  await app.press("id:sidebar-triage");
  await app.waitFor("text:New senders (1)");
  return { app, calls };
}

test("triage screens a new sender first: No files their mail as Noise for good", async () => {
  const { app, calls } = await screening();
  expect(app.shows("id:triage-decisions")).toBe(false);
  await app.press("id:triage-screen-no-t3");
  await app.waitFor("id:triage-decisions");
  expect(calls.find((c) => c.method === "triage.rule")?.params).toEqual({ pattern: "s3@example.com", rule: "noise" });
  expect(calls.find((c) => c.method === "triage.decide")?.params).toMatchObject({ threadId: "t3", decision: "noise" });
  expect(app.shows("text:Subject 1")).toBe(true);
});

test("triage Screener shows one row per sender, No files all their mail, and one Undo takes it back", async () => {
  // Four conversations waiting, one address.
  const { app, calls } = await screening({ sameSender: true });
  expect(app.shows("text:Sender 3 <s3@example.com> · 4 conversations")).toBe(true);
  expect(app.shows("text:Subject 7")).toBe(true);
  expect(app.shows("text:Subject 8")).toBe(false);
  expect(app.shows("text:and 1 more")).toBe(true);
  expect(app.shows("id:triage-screen-t6")).toBe(false);
  await app.press("id:triage-screen-no-t3");
  await app.waitFor("id:triage-decisions");
  expect(calls.filter((c) => c.method === "triage.decide").map((c) => c.params.threadId)).toEqual(["t3", "t6", "t7", "t8"]);
  await settle();
  await app.press("id:triage-undo");
  await app.waitFor("text:New senders (1)");
  expect(app.shows("text:Sender 3 <s3@example.com> · 4 conversations")).toBe(true);
  await app.waitUntil(() => calls.some((c) => c.method === "triage.rule" && c.params.rule === null));
});

test("triage Screener Yes lets the sender in, and Later leaves them in the queue", async () => {
  const { app, calls } = await screening();
  await app.press("id:triage-screen-yes-t3");
  await app.waitFor("id:triage-decisions");
  expect(calls.find((c) => c.method === "triage.rule")?.params).toEqual({ pattern: "s3@example.com", rule: "screened_in" });
  expect(calls.some((c) => c.method === "triage.decide")).toBe(false);
});

test("triage Screener Later shows the queue with the new sender still in it", async () => {
  const { app, calls } = await screening();
  await app.press("id:triage-screen-later");
  await app.waitFor("id:triage-decisions");
  expect(calls.some((c) => c.method === "triage.rule")).toBe(false);
});

test("triage reads TLDRs ahead in queue order, shows one, and a suggestion fills the reply without choosing who it goes to", async () => {
  const { app, calls } = await start({ ai: true, delivered: true });
  await app.waitFor("text:Wants the revised quote by Friday");
  expect(app.shows("text:Changed: She accepted the 3-year term")).toBe(true);
  const ahead = calls.find((c) => c.method === "triage.briefsAhead" && c.params.accountId === "m365:me@contoso.com")!.params;
  expect(ahead.messageIds.slice(0, 2)).toEqual(["a1", "b1"]);
  expect(calls.find((c) => c.method === "triage.brief")!.params).toEqual({ accountId: "m365:me@contoso.com", messageId: "a1" });
  await app.press("id:triage-reply-open");
  await app.waitFor("text:To s1@example.com");
  await app.press("id:triage-suggestion-0");
  await app.press("id:triage-send");
  await app.waitFor("text:Subject 2");
  const composed = calls.find((c) => c.method === "message.compose")?.params.fields;
  expect(composed.to).toBe("s1@example.com");
  expect(composed.body.startsWith("Yes, Friday works.\n\n-- \nMe")).toBe(true);
});

test("triage shows no TLDR without an OpenAI key", async () => {
  const { app, calls } = await start();
  await app.waitFor("text:The whole of message a1, well past any preview.");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.brief"));
  await new Promise((resolve) => setTimeout(resolve, 300));
  expect(app.shows("id:triage-tldr")).toBe(false);
});

// The highlighted (primary) decision is the one whose fill differs from the plain buttons'.
const fill = (app: any, id: string) => app.viewStyle(`id:${id}`)?.backgroundColor;

test("triage highlights the suggested decision instead of Reply, with its confidence and reason, and keeps it with yours", async () => {
  const { app, calls } = await start({ suggest: 0.94 });
  await app.waitFor("text:Suggested: Noise · 94% · 14 of 15 from this sender went unread or to Noise");
  expect(app.shows("text:Noise ★")).toBe(false);
  expect(fill(app, "triage-noise")).not.toBe(fill(app, "triage-reply-open"));
  expect(fill(app, "triage-reply-open")).toBe(fill(app, "triage-done"));
  await app.press("id:triage-noise");
  await app.waitFor("text:Subject 2");
  expect(calls.find((c) => c.method === "triage.decide")?.params).toMatchObject({ decision: "noise", suggested: "noise", confidence: 0.94 });
});

test("with no suggestion, Reply is the highlighted decision", async () => {
  const { app } = await start();
  await app.waitFor("id:triage-reply-open");
  await app.waitUntil(() => !!fill(app, "triage-reply-open"));
  expect(fill(app, "triage-reply-open")).not.toBe(fill(app, "triage-noise"));
});

test("triage shows Claude's suggestion when learning is unsure", async () => {
  const { app } = await start({ suggest: 0.3, ai: true });
  await app.waitFor("text:OpenAI suggests: Finance · A statement with nothing to do");
  expect(fill(app, "triage-finance")).not.toBe(fill(app, "triage-noise"));
  expect(fill(app, "triage-noise")).toBe(fill(app, "triage-reply-open"));
});

test("triage proposes client domains from history, and Not a client is remembered", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-settings");
  await app.waitFor("text:globex.example · you replied in 4 of 5 conversations");
  // A domain already on the list is not proposed.
  expect(app.shows("id:triage-client-suggestion-acme.example")).toBe(false);
  await app.press("id:triage-client-dismiss-globex.example");
  await settle();
  expect(app.shows("id:triage-client-suggestion-globex.example")).toBe(false);
  const saved = calls.find((c) => c.method === "Backend.writeConfig" && c.params.name === "triage.json");
  expect(JSON.parse(saved!.params.text)).toEqual({ notClients: ["globex.example"] });
});

test("triage shows confident piles before Needs you, Accept all files the pile and one Undo takes it back", async () => {
  const { app, calls } = await start({ piles: true }, "id:triage-piles");
  expect(app.shows("text:Noise (2)")).toBe(true);
  // A lone Finance suggestion is not a pile: it waits in Needs you.
  expect(app.shows("text:Confirm piles (2)")).toBe(true);
  expect(app.shows("id:triage-pile-accept-finance")).toBe(false);
  await app.press("id:triage-pile-accept-noise");
  await app.waitFor("text:Subject 1");
  const decided = calls.filter((c) => c.method === "triage.decide").map((c) => [c.params.threadId, c.params.decision, c.params.suggested]);
  expect(decided).toEqual([["t2", "noise", "noise"], ["t4", "noise", "noise"]]);
  await settle();
  await app.press("id:triage-undo");
  await app.waitFor("id:triage-piles");
  await settle();
  expect(calls.filter((c) => c.method === "triage.undo").length).toBe(2);
  expect(app.shows("text:Noise (2)")).toBe(true);
});

test("triage Not this takes a conversation out of its pile, and the one left is no longer a pile", async () => {
  const { app, calls } = await start({ piles: true }, "id:triage-piles");
  await app.press("id:triage-pile-review-noise");
  await app.waitFor("id:triage-pile-row-t2");
  await app.press("id:triage-pile-out-t2");
  await app.waitFor("text:Subject 1");
  expect(app.shows("id:triage-piles")).toBe(false);
  expect(calls.some((c) => c.method === "triage.decide")).toBe(false);
});

test("triage settings show what each threshold would have done, and Automatic is saved", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-settings");
  await app.waitFor("id:triage-automation-noise");
  expect(app.shows("text:Automatic: would have filed 35 of 50 · 1 you'd have changed · Pile: would have filed 45 of 50 · 3 you'd have changed")).toBe(true);
  expect(app.shows("text:Automatic: learning (3 examples so far) · Pile: learning (3 examples so far)")).toBe(true);
  await app.press("id:triage-automatic-noise");
  await settle();
  const saved = calls.find((c) => c.method === "triage.setAutomation");
  expect(saved?.params).toEqual({ decision: "noise", automatic: true, autoAt: 0.92, pileAt: 0.7 });
  await app.press("id:triage-auto-at-noise-up");
  await settle();
  expect(calls.filter((c) => c.method === "triage.setAutomation").at(-1)?.params.autoAt).toBe(0.93);
});

test("triage Auto-triaged lists what was filed without you, with Undo", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-auto");
  await app.waitFor("text:Weekly deals");
  await app.press("id:triage-auto-undo-f1");
  await app.waitFor("text:Back in the Inbox");
  expect(calls.find((c) => c.method === "triage.undo")?.params).toEqual({ accountId: "m365:me@contoso.com", decisionIds: [31, 32] });
});

test("triage Orders groups orders by where they are and marks receipts as business", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-orders");
  await app.waitFor("text:Arriving");
  expect(app.shows("text:Amazon · 203-1")).toBe(true);
  expect(app.shows("text:Shipped · due 2026-12-09 · UPS 1Z999 · $24.10")).toBe(true);
  expect(app.shows("text:Receipts and earlier orders")).toBe(true);
  await app.press("id:triage-order-business-o3");
  await settle();
  expect(calls.find((c) => c.method === "triage.business")?.params).toEqual({ accountId: "m365:me@contoso.com", messageIds: ["o3"], business: true });
});

test("triage Digest shows stories by topic, and votes teach what comes first", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-digest");
  await app.waitFor("text:A model ships");
  expect(app.shows("text:In The Batch")).toBe(true);
  expect(calls.some((c) => c.method === "triage.digestOpened" && c.params.id === 7)).toBe(true);
  await app.press("id:triage-story-down-0");
  await settle();
  expect(calls.find((c) => c.method === "triage.digestVote")?.params).toEqual({
    digestId: 7, item: 0, vote: "down", on: true, topic: "AI", sources: ["batch@news.example"],
  });
});

test("triage groups a pile's review by sender domain, and accepts one domain at a time", async () => {
  const { app, calls } = await start({ piles: true }, "id:triage-piles");
  await app.press("id:triage-pile-review-noise");
  await app.waitFor("text:example.com (2)");
  await app.press("id:triage-pile-domain-accept-example.com");
  await app.waitFor("text:Subject 1");
  expect(calls.filter((c) => c.method === "triage.decide").map((c) => c.params.threadId)).toEqual(["t2", "t4"]);
  await settle();
  await app.press("id:triage-undo");
  await app.waitFor("id:triage-piles");
  await settle();
  expect(calls.filter((c) => c.method === "triage.undo").length).toBe(2);
});

test("OpenAI's reading is the suggestion, beside what your history says, and unread conversations are named", async () => {
  const { app } = await start({ openai: true });
  await app.waitFor("text:OpenAI suggests: Orders · 93% · your history says Noise");
  expect(app.shows("id:triage-reading")).toBe(true);
  await app.waitFor("text:OpenAI is reading 1 conversation. Until it has, they wait in Needs you; piles fill in as it goes.");
});

test("an OpenAI key is checked before it is kept, and a refused one says why", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-settings");
  await app.waitFor("id:triage-classifier-key");
  await app.type("id:triage-classifier-key", "sk-refused-key-000000000");
  await app.press("id:triage-classifier-save");
  await app.waitFor("text:OpenAI refused the key");
  expect(app.shows("id:triage-classifier-on")).toBe(false);
  // A refused key stays in the field to be corrected.
  await app.clear("id:triage-classifier-key");
  await app.type("id:triage-classifier-key", "sk-proj-good-key-0000000");
  await app.press("id:triage-classifier-save");
  await app.waitFor("text:On · gpt-6-luna · 12 read since Omamail started");
  expect(calls.filter((c) => c.method === "triage.setClassifierKey").map((c) => c.params.key))
    .toEqual(["sk-refused-key-000000000", "sk-proj-good-key-0000000"]);
  // Your rules start from the default; saving keeps them and reads the Inbox again.
  await app.waitFor("text:- GitHub notifications are noise.");
  await app.type("id:triage-classifier-rules-text", "\n- Family mail is never Done.");
  await app.press("id:triage-classifier-rules-save");
  await app.waitFor("text:Saved. OpenAI is reading the Inbox again with them.");
  const written = calls.filter((c) => c.method === "Backend.writeConfig").map((c) => JSON.parse(c.params.text));
  expect(written.at(-1)?.classifierRules).toBe("- GitHub notifications are noise.\n- Family mail is never Done.");
  expect(calls.some((c) => c.method === "triage.classifierReread")).toBe(true);
  // The key is never written to a settings file.
  expect(calls.some((c) => c.method === "Backend.writeConfig" && String(c.params.text).includes("sk-"))).toBe(false);
});

test("Follow-ups lists what is overdue first, sets a follow-up on a send with a date, and finishes one with Undo", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-followups");
  await app.waitFor("text:Overdue (1)");
  expect(app.shows("text:Later (1)")).toBe(true);
  expect(app.shows("text:Sent without a follow-up (2)")).toBe(true);
  expect(app.shows("text:They replied: Invoice 42")).toBe(true);
  // What you owe is answered, not nudged.
  expect(app.shows("id:triage-followup-nudge-s2")).toBe(true);
  expect(app.accessibility("id:triage-followup-nudge-s2")?.name).toBe("Reply...");
  expect(app.accessibility("id:triage-followup-nudge-s1")?.name).toBe("Nudge...");

  await app.press("id:triage-sent-waiting-s3");
  await app.press("id:triage-followup-due-s3-tomorrow");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.followUpSet"));
  expect(calls.find((c) => c.method === "triage.followUpSet")?.params).toEqual({
    accountId: "m365:me@contoso.com", threadId: "ts3", id: "s3", kind: "waiting", due: "2026-12-08T17:00:00Z",
  });
  expect(app.shows("text:Sent without a follow-up (1)")).toBe(true);

  await app.press("id:triage-followup-done-s1");
  await app.waitUntil(() => calls.filter((c) => c.method === "triage.followUpSet").length === 2);
  expect(calls.filter((c) => c.method === "triage.followUpSet")[1].params.kind).toBe("done");
  await app.waitFor("text:Follow-up done");
  await app.press("id:toast-followup-s1-action");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.undo" && c.params.decisionIds?.[0] === 77));
});

test("Follow-ups offers the ledger's follow-up for a send in one press", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-followups");
  await app.waitFor("text:sent Sun 6 · You wrote: Book the table");
  expect(app.shows("id:triage-sent-suggested-s3")).toBe(false);
  expect(app.accessibility("id:triage-sent-suggested-s5")?.name).toBe("You owe them · Wed 9");
  await app.press("id:triage-sent-suggested-s5");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.followUpSet"));
  expect(calls.find((c) => c.method === "triage.followUpSet")?.params).toEqual({
    accountId: "m365:me@contoso.com", threadId: "ts5", id: "s5", kind: "owe", due: "2026-12-09T17:00:00Z",
  });
});

test("Commitments lists what you owe by due date, then what you wait on, and closes one with Undo", async () => {
  const { app, calls } = await start();
  await app.press("id:triage-view-commitments");
  await app.waitFor("text:Send the revised quote");
  expect(app.shows("text:Reading 3+ more messages for promises. Refresh in a minute.")).toBe(true);
  // What you owe comes first: overdue, then undated; then what you wait on.
  expect(app.shows("id:triage-commitments-owe")).toBe(true);
  expect(app.shows("text:Overdue (1)")).toBe(true);
  expect(app.shows("text:No date (1)")).toBe(true);
  expect(app.shows("text:They owe you · Bob")).toBe(true);
  expect(app.shows("id:triage-commitment-answered-2")).toBe(true);
  expect(app.shows("id:triage-commitment-answered-1")).toBe(false);
  expect(app.shows("text:Done this week (1)")).toBe(true);
  expect(app.accessibility("id:triage-commitment-reply-1")?.name).toBe("Reply...");
  expect(app.accessibility("id:triage-commitment-reply-2")?.name).toBe("Nudge...");

  await app.press("id:triage-commitment-done-1");
  await app.waitUntil(() => calls.some((c) => c.method === "triage.commitmentSet"));
  expect(calls.find((c) => c.method === "triage.commitmentSet")!.params).toEqual({ accountId: "m365:me@contoso.com", id: 1, status: "done" });
  await app.waitFor("text:Marked done");
  await app.press("id:toast-commitment-1-action");
  await app.waitUntil(() => calls.filter((c) => c.method === "triage.commitmentSet").length === 2);
  expect(calls.filter((c) => c.method === "triage.commitmentSet")[1].params).toEqual({
    accountId: "m365:me@contoso.com", id: 1, status: "open", due: "2026-01-02T17:00:00Z",
  });

  await app.press("id:triage-commitment-drop-3");
  await app.waitUntil(() => calls.filter((c) => c.method === "triage.commitmentSet").length === 3);
  expect(calls.filter((c) => c.method === "triage.commitmentSet")[2].params.status).toBe("dropped");

  await app.press("id:triage-commitment-extend-2");
  await app.press("id:triage-followup-due-c2-tomorrow");
  await app.waitUntil(() => calls.filter((c) => c.method === "triage.commitmentSet").length === 4);
  expect(calls.filter((c) => c.method === "triage.commitmentSet")[3].params).toEqual({ accountId: "m365:me@contoso.com", id: 2, due: "2026-12-08T17:00:00Z" });
});
