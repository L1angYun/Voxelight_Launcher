import assert from "node:assert/strict";
import test from "node:test";
import { expectedRuns } from "./harness-results.mjs";

const success = (...lines) => ({ code: "0x00000000", lines });
const post = "RESULT mode=postinit onload=0x10006 getenv_before_onload=0 getenv_after_plain_exit=1 "
  + "getenv_after_attached_exit=1 detach_after_attached_exit=1 getenv_after_unload=0 detach_after_unload=0 attach=0";

test("zero detach counters cannot pass postinit", () => {
  assert.equal(expectedRuns("patched", "postinit", [success(post)]), true);
  for (const field of ["getenv_after_plain_exit", "getenv_after_attached_exit", "detach_after_attached_exit"]) {
    assert.equal(expectedRuns("patched", "postinit", [success(post.replace(field + "=1", field + "=0"))]), false);
  }
  for (const field of ["getenv_before_onload", "getenv_after_unload", "detach_after_unload", "attach"]) {
    assert.equal(expectedRuns("patched", "postinit", [success(post.replace(field + "=0", field + "=1"))]), false);
  }
});

test("each successful child must report exactly one result for its own mode", () => {
  for (const mode of ["detach", "fakevm", "postinit", "tlsfail"]) {
    assert.equal(expectedRuns("patched", mode, [success()]), false);
  }
  assert.equal(expectedRuns("patched", "postinit", [success(post), success()]), false);
  assert.equal(expectedRuns("patched", "postinit", [success(post, post)]), false);
  assert.equal(expectedRuns("patched", "fakevm", [success(post)]), false);
  assert.equal(expectedRuns("patched", "tlsfail", [success("RESULT mode=tlsfail onload=0xffffffff getenv_after_exit=0")]), true);
});
