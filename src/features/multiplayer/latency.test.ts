import { describe, expect, it } from "vitest";
import { latencyBandToStatus, resolveStatusMark } from "../../components/ui/StatusMark";
import { classifyLatency, type LatencyBand } from "./latency";

describe("classifyLatency", () => {
  it("keeps an unchecked server unknown", () => {
    expect(classifyLatency(undefined, undefined)).toBe("unknown");
    expect(classifyLatency(undefined, 42)).toBe("unknown");
  });

  it("marks an unreachable server offline regardless of a stale latency", () => {
    expect(classifyLatency(false, undefined)).toBe("offline");
    expect(classifyLatency(false, 20)).toBe("offline");
  });

  it("treats 150 ms as good and 151 ms as slow", () => {
    expect(classifyLatency(true, 60)).toBe("good");
    expect(classifyLatency(true, 150)).toBe("good");
    expect(classifyLatency(true, 151)).toBe("slow");
  });

  it("keeps an online server without a reported latency good", () => {
    expect(classifyLatency(true, undefined)).toBe("good");
  });
});

describe("the shared four-state latency mark", () => {
  it.each([
    ["good", "square", "success"],
    ["slow", "square", "warning"],
    ["offline", "hollow", "warning"],
    ["unknown", "diamond-compact", "muted"],
  ] as const)("draws %s as a %s %s mark", (band: LatencyBand, shape, tone) => {
    const mark = resolveStatusMark(latencyBandToStatus(band));
    expect(mark.shape).toBe(shape);
    expect(mark.tone).toBe(tone);
  });
});

