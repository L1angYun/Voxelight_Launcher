// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { CornerBrackets } from "./CornerBrackets";

describe("CornerBrackets", () => {
  it("renders four aria-hidden L-shaped corner markers inside the container", () => {
    const html = renderToStaticMarkup(<CornerBrackets />);
    expect(html).toContain('aria-hidden="true"');
    for (const pos of ["tl", "tr", "bl", "br"]) {
      expect(html).toContain(`vx-corner-brackets__corner--${pos}`);
    }
  });
});
