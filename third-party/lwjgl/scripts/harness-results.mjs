// Match the entire result from each child. An exit code alone cannot tell
// whether the fake VM actually saw the attached thread detach.
export function expectedRuns(kind, mode, results) {
  const stock = kind === "original";
  if (!results.length) return false;
  if (stock && (mode === "detach" || mode === "fakevm")) {
    return results.every(({ code }) => code === "0xC0000005");
  }
  let expected;
  if (mode === "detach") {
    expected = "survived=1";
  } else if (mode === "tlsfail") {
    expected = stock ? "onload=0x10006 getenv_after_exit=1" : "onload=0xffffffff getenv_after_exit=0";
  } else if (mode === "fakevm" || mode === "postinit") {
    // Stock still queries the VM on thread exit after JNI_OnUnload.
    const after = stock ? 1 : 0;
    expected = "onload=0x10006 getenv_before_onload=0 getenv_after_plain_exit=1 "
      + "getenv_after_attached_exit=1 detach_after_attached_exit=1 "
      + `getenv_after_unload=${after} detach_after_unload=${after} attach=0`;
  } else {
    return false;
  }
  return results.every(({ code, lines }) => code === "0x00000000"
    && lines.length === 1 && lines[0] === `RESULT mode=${mode} ${expected}`);
}
