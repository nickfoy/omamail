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

function backend(calls: { method: string; params: any }[]) {
  return {
    "omamail-native": {
      "Backend.request": (method: string, params: any) => {
        calls.push({ method, params });
        switch (method) {
          case "accounts.read":
            return { result: { revision: "r1", registry: { version: 1, accounts: ACCOUNTS, activeId: "" } } };
          case "triage.queue": {
            const list = params.accountId === "m365:me@contoso.com"
              ? [conversation(1, ["a1", "a2"]), conversation(2, ["b1"]), conversation(3, ["c1"])]
              : [];
            return { result: { total: list.length, complete: true, conversations: list, deadlines: DEADLINES } };
          }
          case "triage.decide":
            return { result: { decisionIds: params.ids.map((_: string, i: number) => 10 + i), succeededIds: params.ids, failedIds: [], error: null } };
          case "reader.open":
            return { result: { nativeContent: { body: { text: `The whole of message ${params.id}, well past any preview.`, source: "text" }, attachments: [] }, nativeRender: {} } };
          case "triage.undo":
            return { result: { succeededIds: ["a1", "a2"], failedIds: [], error: null } };
          default:
            return { result: null };
        }
      },
      "Backend.nextEvent": () => null,
      "Backend.shutdown": () => undefined,
      "Backend.os": () => "linux",
      "Backend.readConfig": (name: string) => (name === "analytics.json" ? "false" : null),
      "Backend.writeConfig": () => undefined,
    },
  };
}

async function start() {
  const calls: { method: string; params: any }[] = [];
  const app = await open("../../../App.tsx", { modules: backend(calls), width: 1280, height: 820, platform: "linux" });
  await app.waitFor("id:sidebar-triage");
  await app.press("id:sidebar-triage");
  await app.waitFor("text:Subject 1");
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
