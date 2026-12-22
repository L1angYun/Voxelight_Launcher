// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const starts: number[] = [], stops: number[] = [];
let created = 0, decodeGate: Promise<void> = Promise.resolve();
class FakeContext {
  state = "running"; currentTime = 0; destination = {};
  constructor() { created++; }
  resume = vi.fn(async () => { this.state = "running"; });
  suspend = vi.fn(async () => { this.state = "suspended"; });
  decodeAudioData = async (data: ArrayBuffer) => { await decodeGate; return { bytes: data.byteLength }; };
  createGain = () => ({ gain: { setValueAtTime() {}, linearRampToValueAtTime() {} }, connect: (to: unknown) => to });
  createBufferSource = () => ({
    connect: (to: unknown) => to, addEventListener() {},
    start: (at: number) => { starts.push(at); }, stop: (at: number) => { stops.push(at); },
  });
}
const settle = async () => { for (let turn = 0; turn < 50 && !starts.length; turn++) await new Promise(done => setTimeout(done, 5)); };

let sounds: typeof import("./sounds");
beforeEach(async () => {
  starts.length = stops.length = 0; created = 0; decodeGate = Promise.resolve();
  vi.stubGlobal("AudioContext", FakeContext);
  vi.resetModules();
  sounds = await import("./sounds");
});
afterEach(() => vi.unstubAllGlobals());

it("opens no audio device while sounds are off", async () => {
  sounds.playSound("launch");
  await new Promise(done => setTimeout(done, 20));
  expect(created).toBe(0);
});

it("starts on the beat and shares one context", async () => {
  sounds.setSoundEnabled(true);
  sounds.playSound("gate-open", { delayMs: 860 });
  await settle();
  expect(starts[0]).toBeGreaterThan(.4);
  expect(starts[0]).toBeLessThanOrEqual(.86);
  starts.length = 0;
  sounds.playSound("launch");
  await settle();
  expect(starts).toHaveLength(1);
  expect(created).toBe(1);
});

it("cancels a sound that has not started and fades one that has", async () => {
  sounds.setSoundEnabled(true);
  sounds.playSound("flip")();
  await new Promise(done => setTimeout(done, 40));
  expect(starts).toHaveLength(0);
  sounds.playSound("return");
  await settle();
  sounds.setSoundEnabled(false);
  expect(stops).toHaveLength(1);
});

it("never lets out the head of a scheduled sound that is cancelled", async () => {
  sounds.setSoundEnabled(true);
  const stop = sounds.playSound("gate-open", { delayMs: 860 });
  await settle();
  expect(starts[0]).toBeGreaterThan(0);
  stop();
  // The clock still reads 0, so a stop at 0 comes before the first sample.
  expect(stops).toEqual([0]);
});

it("drops a sound that would come long after its moment", async () => {
  let open!: () => void;
  decodeGate = new Promise(done => { open = done; });
  sounds.setSoundEnabled(true);
  sounds.playSound("reply");
  await new Promise(done => setTimeout(done, 300));
  open();
  await new Promise(done => setTimeout(done, 20));
  expect(starts).toHaveLength(0);
});

it("lets the setting be heard as it is switched on", async () => {
  sounds.playSound("welcome", { preview: true });
  await settle();
  expect(starts).toHaveLength(1);
});
