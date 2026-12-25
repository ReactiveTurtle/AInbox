import test from "node:test";
import assert from "node:assert/strict";
import { resolve, basename } from "node:path";
import { projectContextFor, validProjectContext } from "../src/project-context.mjs";

test("exact configured name and text icon are preserved without paths/native metadata", () => {
  const result = projectContextFor({ name: "AInbox <b>literal</b>", canonical: resolve("private/project"), icon: { override: "🧰", color: "private" }, commands: { start: "PRIVATE" } });
  assert.deepEqual(result, { title: "AInbox <b>literal</b>", iconText: "🧰" });
  assert.ok(validProjectContext(result));
});
test("missing name uses verified canonical basename; images/URLs are not text icons", () => {
  const canonical = resolve("private/canonical-project");
  for (const icon of [undefined, { url: "https://example.invalid/icon.png" }, { override: "data:image/png;base64,PRIVATE" }, { url: resolve("icon.png") }]) {
    assert.deepEqual(projectContextFor({ canonical, icon }), { title: basename(canonical), iconText: "📁" });
  }
});
test("invalid metadata is omitted or falls back without truncation or interpreting URLs", () => {
  assert.equal(projectContextFor({ canonical: "not-an-absolute-path" }), undefined);
  assert.equal(projectContextFor({ name: "line\nbreak" }), undefined);
  const canonical=resolve("project");
  assert.deepEqual(projectContextFor({ name: "x".repeat(241), canonical }), { title: "project", iconText: "📁" });
  for (const value of [null, [], { title: "" }, { title: "P", iconText: "" }, { title: "P", iconText: "📁".repeat(17) }, { title: "P", url: "https://invalid" }]) assert.equal(validProjectContext(value), false);
});
