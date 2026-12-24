import assert from "node:assert/strict";
import { describe, it, test } from "node:test";

import { parse } from "../src/parse.mjs";

test("reads a number", (t) => {
  t.assert.strictEqual(parse("1"), 1);
  t.assert.strictEqual(parse("-1"), -1);
});

test("reads a list", async (t) => {
  await t.test("that is empty", () => {
    assert.deepEqual(parse("[]"), []);
  });
  assert.deepEqual(parse("[1, 2]"), [1, 2]);
});

describe("errors", { concurrency: true }, () => {
  it("names the line", () => {
    assert.throws(() => parse("\n["), { line: 2 });
  });

  it("refuses what follows", () => {
    assert.throws(() => parse("1 2"), /unexpected/);
  });
});
