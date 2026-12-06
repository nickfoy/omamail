// What Claude answers is only used when it is the JSON asked for, clipped.
import { expect, test } from "nsh/test";
import { parseBrief } from "./brief";

test("a brief is read from the JSON in the answer, and anything else is no brief", () => {
  expect(parseBrief('Sure. {"ask": "  Wants a\\nquote ", "changed": "", "replies": ["Yes", 3, "", "No", "Maybe", "Later"]}')).toEqual({
    ask: "Wants a quote", changed: "", replies: ["Yes", "No", "Maybe"], decision: "", why: "",
  });
  expect(parseBrief('{"ask": "FYI", "decision": "finance", "why": "A statement"}')!.decision).toBe("finance");
  // A decision the row does not offer is no decision.
  expect(parseBrief('{"ask": "FYI", "decision": "send", "why": "Send it now"}')).toMatchObject({ decision: "", why: "" });
  expect(parseBrief("I cannot help with that.")).toBeNull();
  expect(parseBrief('{"ask": ""}')).toBeNull();
  expect(parseBrief('{"ask": "FYI", "replies": "Yes"}')).toEqual({ ask: "FYI", changed: "", replies: [], decision: "", why: "" });
  expect(parseBrief("{not json}")).toBeNull();
  expect(parseBrief(JSON.stringify({ ask: "x".repeat(500) }))!.ask.length).toBe(201);
});
