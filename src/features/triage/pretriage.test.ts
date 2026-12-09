import { expect, test } from "nsh/test";
import { digestDue, orderSections, parseDigest, rankTopics, replayAt, type OrderLine } from "./pretriage";

const item = (links: string[]) => ({
  accountId: "a", messageId: "m", threadId: "t", from: { name: "N" }, subject: "S", date: null, text: "x", links,
});

test("a Digest keeps only stories from real newsletters and links they held", () => {
  const output = 'ok {"topics": [{"name": "AI", "stories": [' +
    '{"title": "Real", "summary": "Two  lines.", "from": [0, 0, 5], "links": ["https://a.example/1", "https://evil.example/x"]},' +
    '{"title": "Nowhere", "summary": "", "from": [9], "links": []}]}, {"name": "Empty", "stories": []}]}';
  const topics = parseDigest(output, [item(["https://a.example/1"])]);
  expect(topics).toEqual([{ name: "AI", stories: [{ title: "Real", summary: "Two lines.", from: [0], links: ["https://a.example/1"] }] }]);
  expect(parseDigest("no json", [])).toBe(null);
});

test("liked topics come first, the rest keep their order", () => {
  const t = (name: string) => ({ name, stories: [] });
  expect(rankTopics([t("A"), t("B"), t("C")], { C: 2, A: -1 }).map((x) => x.name)).toEqual(["C", "B", "A"]);
});

test("the Digest is due once a day after its time", () => {
  const at = new Date(2026, 11, 6, 17, 31);
  expect(digestDue(new Date(2026, 11, 6, 17, 0), null)).toBe(false);
  expect(digestDue(at, null)).toBe(true);
  expect(digestDue(at, new Date(2026, 11, 6, 17, 30, 30).toISOString())).toBe(false);
  expect(digestDue(at, new Date(2026, 11, 5, 17, 30).toISOString())).toBe(true);
});

test("a threshold's replay counts what is at or above it", () => {
  const replay = { total: 10, samples: 40, byConfidence: [[70, 4, 1], [90, 5, 0]] as [number, number, number][] };
  expect(replayAt(replay, 0.9)).toEqual([5, 0]);
  expect(replayAt(replay, 0.7)).toEqual([9, 1]);
  expect(replayAt(null, 0.7)).toEqual([0, 0]);
});

test("orders are arriving, delivered this week, or receipts", () => {
  const now = new Date("2026-12-06T12:00:00Z");
  const o = (status: OrderLine["status"], date: string) => ({ status, date } as OrderLine);
  const list = [o("shipped", "2026-12-05"), o("delivered", "2026-12-04"), o("delivered", "2026-11-01"), o("receipt", "2026-12-01")];
  expect(orderSections(list, now).map((s) => [s.title, s.orders.length])).toEqual([
    ["Arriving", 1], ["Delivered this week", 1], ["Receipts and earlier orders", 2],
  ]);
});

test("a pile groups by sender domain, biggest first", async () => {
  const { byDomain } = await import("./store");
  const c = (id: string, email: string) => ({ threadId: id, from: { email } }) as any;
  const groups = byDomain([c("1", "a@x.com"), c("2", "B@Y.com"), c("3", "c@y.com"), c("4", "")]);
  expect(groups.map((g) => [g.domain, g.conversations.length])).toEqual([["y.com", 2], ["(no address)", 1], ["x.com", 1]]);
});

test("OpenAI's verdicts change suggestions and bands in place, but the conversation in front stays put", async () => {
  const { applyRebands } = await import("./store");
  const c = (n: number) => ({ threadId: `t${n}`, ids: [`m${n}`], latestId: `m${n}`, subject: "", snippet: "", from: {}, date: "", count: 1, unread: true, band: "you" as const, reading: true });
  const q = { state: "ready" as const, error: "", conversations: [c(1), c(2), c(3)], complete: true, deadlines: [], at: 0 };
  const read = { decision: "order", confidence: 0.93, score: 0, reason: "", by: "openai" as const };
  const next = applyRebands(q, [
    { threadId: "t1", suggestion: read, learned: null, band: "pile", reading: false },
    { threadId: "t2", suggestion: read, learned: null, band: "pile", reading: false },
  ]);
  expect(next.map((x) => x.band)).toEqual(["you", "pile", "you"]);
  expect(next.map((x) => x.reading)).toEqual([false, false, true]);
  expect(next[0].suggestion?.by).toBe("openai");
  expect(next.map((x) => x.threadId)).toEqual(["t1", "t2", "t3"]);
});

test("decisions reach Outlook two at a time per mailbox, in order, and a failure frees its place", async () => {
  const { lanes } = await import("./store");
  const run = lanes(2);
  const started: string[] = [];
  const finish: Record<string, (ok: boolean) => void> = {};
  const job = (name: string) => () => {
    started.push(name);
    return new Promise<string>((resolve, reject) => { finish[name] = (ok) => (ok ? resolve(name) : reject(new Error(name))); });
  };
  const settle = () => new Promise((r) => setTimeout(r, 0));
  const a = run("m1", job("a"));
  const b = run("m1", job("b"));
  const c = run("m1", job("c"));
  const other = run("m2", job("x"));
  await settle();
  // A second mailbox is not held up by the first.
  expect(started).toEqual(["a", "b", "x"]);
  finish.a(false);
  expect(await a.then(() => "kept", (e: Error) => e.message)).toBe("a");
  await settle();
  expect(started).toEqual(["a", "b", "x", "c"]);
  finish.b(true); finish.c(true); finish.x(true);
  expect(await Promise.all([b, c, other])).toEqual(["b", "c", "x"]);
});

test("open follow-ups are grouped overdue, due today and later, soonest first", async () => {
  const { followUpSections, applied } = await import("./followups");
  const now = new Date(2026, 11, 7, 12, 0);
  const at = (h: number, d = 7) => new Date(2026, 11, d, h, 0).toISOString();
  const item = (id: string, due: string | null) => ({ id, threadId: id, subject: id, to: [], kind: "waiting" as const, due, sentAt: null });
  const sections = followUpSections([item("later", at(9, 9)), item("today", at(17)), item("late", at(9)), item("late2", at(8, 6))], now);
  expect(sections.map((s) => [s.title, s.items.map((i) => i.id)])).toEqual([
    ["Overdue", ["late2", "late"]], ["Due today", ["today"]], ["Later", ["later"]],
  ]);
  const lists = { state: "ready" as const, open: [item("a", at(9))], unset: [{ ...item("b", null), kind: null }], cleared: [], deadlines: [] };
  const set = applied(lists, lists.unset[0], "owe", at(17));
  expect(set.unset).toEqual([]);
  expect(set.open.map((i) => [i.id, i.kind, i.due])).toEqual([["a", "waiting", at(9)], ["b", "owe", at(17)]]);
  expect(applied(lists, lists.open[0], "done").open).toEqual([]);
});

test("commitments are grouped by when they are due, one direction at a time, undated last", async () => {
  const { commitmentSections } = await import("./commitments");
  const now = new Date(2026, 11, 8, 12, 0);
  const at = (d: number, h = 17) => new Date(2026, 11, d, h).toISOString();
  const c = (id: number, direction: "owe" | "waiting", due: string | null) => ({
    id, threadId: "t", messageId: "m", direction, who: "Ann", what: "x", due, subject: "", sourceDate: null, status: "open" as const, answered: false,
  });
  const sections = commitmentSections([c(1, "owe", at(9)), c(2, "owe", null), c(3, "owe", at(8)), c(4, "owe", at(7)), c(5, "waiting", at(7))], "owe", now);
  expect(sections.map((s) => [s.title, s.items.map((i) => i.id)])).toEqual([
    ["Overdue", [4]], ["Due today", [3]], ["Later", [1]], ["No date", [2]],
  ]);
  expect(commitmentSections([c(5, "waiting", at(7))], "owe", now)).toEqual([]);
});
