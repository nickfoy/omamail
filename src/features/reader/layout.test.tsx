// Original lays a message out as its sender did: a table in a centred cell
// starts its text at the left, a headline stays larger than the text under
// it, cells side by side stay side by side, and a link drawn as a button is
// a button. Synthetic fixture; shots on a real platform only.
import { expect, open, test } from "nsh/test";
import { assertGuarded, openGuarded } from "../../testing/previewGuard";
import { LAYOUT_LINES } from "./fixtures/sample";

type App = Awaited<ReturnType<typeof open>>;

async function shot(app: App, path: string) {
  try {
    await app.screenshot(path);
  } catch (error) {
    if (!String((error as Error).message).includes("real platform")) throw error;
  }
}

test("Original draws the sender's layout: text at the start, sizes, columns and a button", async () => {
  const storage = { "preview.palette": "ink", "preview.base": "14", "preview.layout": "1" };
  const { app, guard } = await openGuarded("./fixtures/Preview.tsx", { width: 1000, height: 820, platform: "linux", storage });
  await app.waitFor("text:" + LAYOUT_LINES.headline);
  await app.waitFor("text:" + LAYOUT_LINES.button);
  const at = (line: string) => app.layout("text:" + line)!;
  const headline = at(LAYOUT_LINES.headline);
  const body = at(LAYOUT_LINES.body);
  const label = at(LAYOUT_LINES.label);
  const value = at(LAYOUT_LINES.value);
  // The centred cell centres the table, not the text in it: one left edge.
  expect([Math.abs(headline.x - body.x) <= 1, Math.abs(label.x - body.x) <= 1]).toEqual([true, true]);
  // The headline is larger than the text under it, which reads at the body's size.
  expect(app.spanStyle("text:" + LAYOUT_LINES.headline).fontSize).toBeGreaterThan(app.spanStyle("text:" + LAYOUT_LINES.body).fontSize * 1.5);
  // The total and its value share a line, the value's column ending where the text does.
  expect(Math.abs(label.y - value.y) <= 2).toBe(true);
  expect([value.x >= label.x + label.width - 1, Math.abs(value.x + value.width - (body.x + body.width)) <= 1]).toEqual([true, true]);
  // The button is its own box, padded around its label.
  const button = at(LAYOUT_LINES.button);
  const box = app.layout("label:" + LAYOUT_LINES.button)!;
  expect([box.width > button.width + 20, box.height > button.height + 10]).toEqual([true, true]);
  await shot(app, ".nsh/shots/v2/reader-layout-ink-14.png");
  assertGuarded(guard);
});
