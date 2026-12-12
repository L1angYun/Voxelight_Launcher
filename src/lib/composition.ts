/**
 * Whether an input method still owns this key: Enter and the arrows then pick a
 * candidate. Some of them report only the key code 229.
 */
export function composing(event: { isComposing: boolean; keyCode: number }): boolean {
  return event.isComposing || event.keyCode === 229;
}
