// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { VoxelEmptyGraphic } from "./VoxelEmptyGraphic";

describe("VoxelEmptyGraphic", () => {
  it("renders decorative isometric voxel variant with lattice base and faces", () => {
    const html = renderToStaticMarkup(<VoxelEmptyGraphic variant="voxel" />);
    expect(html).toContain('data-empty-graphic="voxel"');
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain('vx-empty-graphic__lattice" shape-rendering="crispEdges"');
    expect(html.match(/<rect x="\d+" y="\d+" width="2" height="2"/g)).toHaveLength(7);
    expect(html).not.toMatch(/<polygon[^>]*fill=/);
    expect(html).toContain("vx-empty-graphic__fill");
    expect(html.match(/vx-empty-graphic__stroke/g)?.length).toBe(2);
  });

  it("renders isometric drafting blueprint variant without filled faces", () => {
    const html = renderToStaticMarkup(<VoxelEmptyGraphic variant="blueprint" />);
    expect(html).toContain('data-empty-graphic="blueprint"');
    expect(html).toContain('aria-hidden="true"');
    expect(html).toContain("vx-empty-graphic__grid");
    expect(html).not.toContain("vx-empty-graphic__fill");
    expect(html.match(/vx-empty-graphic__stroke/g)?.length).toBe(2);
  });
});
