import { expect, type Page } from "@playwright/test";

/** Records each element's height on every animation frame, in real time, while `act` runs and `ms` pass. */
export async function heightsThrough(page: Page, selectors: Record<string, string>, ms: number, act: () => Promise<void>) {
  await page.evaluate((selectors) => {
    const host = window as unknown as { __heights: Record<string, number[]>; __sampling: boolean; __sampleGeneration?: number };
    // A new measurement retires any frame callback an earlier one left queued, so a
    // slow frame cannot revive it and push duplicate samples into this run.
    const generation = (host.__sampleGeneration ?? 0) + 1;
    host.__sampleGeneration = generation;
    host.__heights = Object.fromEntries(Object.keys(selectors).map(key => [key, []]));
    host.__sampling = true;
    const sample = () => {
      if (!host.__sampling || host.__sampleGeneration !== generation) return;
      for (const [key, selector] of Object.entries(selectors)) {
        host.__heights[key].push(document.querySelector(selector)?.getBoundingClientRect().height ?? -1);
      }
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  }, selectors);
  await act();
  await page.waitForTimeout(ms);
  return page.evaluate(() => {
    const host = window as unknown as { __heights: Record<string, number[]>; __sampling: boolean; __sampleGeneration?: number };
    host.__sampling = false;
    host.__sampleGeneration = (host.__sampleGeneration ?? 0) + 1;
    return host.__heights;
  });
}

/** A box that glides passes through heights between where it was and where it ends, on its way there.
    `back` is how far it may turn back: where parts trade places, one can set off a frame before the other. */
export function expectGlide(heights: number[], label: string, back = 1) {
  const start = heights[0], end = heights[heights.length - 1];
  const low = Math.min(start, end), high = Math.max(start, end);
  const between = heights.filter(value => value > low + 1 && value < high - 1);
  const rounded = heights.map(value => Math.round(value));
  expect.soft(high - low, `${label} changes size: ${rounded.join(" ")}`).toBeGreaterThan(20);
  expect.soft(between.length, `${label} passes through sizes on its way: ${rounded.join(" ")}`).toBeGreaterThanOrEqual(2);
  for (const [index, value] of heights.entries()) {
    if (index) expect.soft(Math.sign(end - start) * (value - heights[index - 1]), `${label} never turns back: ${rounded.join(" ")}`).toBeGreaterThan(-back);
  }
}

/** Parts trading places inside a box: it never leaves the range between where it was and where it ends, nor jumps within it. */
export function expectSteady(heights: number[], label: string, step: number) {
  const start = heights[0], end = heights[heights.length - 1];
  const rounded = heights.map(value => Math.round(value)).join(" ");
  for (const [index, value] of heights.entries()) {
    expect.soft(value, `${label} stays in range: ${rounded}`).toBeGreaterThan(Math.min(start, end) - 6);
    expect.soft(value, `${label} stays in range: ${rounded}`).toBeLessThan(Math.max(start, end) + 6);
    if (index) expect.soft(Math.abs(value - heights[index - 1]), `${label} moves in small steps: ${rounded}`).toBeLessThan(step);
  }
}
