// Look switches. The owner chose the deep light glass and the frosted content
// panels after an A/B (2026-12-11); the other values keep the earlier looks
// reachable. Lite, reduced transparency and high contrast ignore both.
//  - LIGHT_GLASS: "deep" gives the light glass shading, a darker edge, a
//    thicker lower rim and real shadows; "soft" is the earlier light glass.
//  - PANEL_MATERIAL: "frosted" makes the content pages' top-level panels
//    frosted glass like Home; "solid" is the earlier opaque panels.
export const LIGHT_GLASS: "soft" | "deep" = "deep";
export const PANEL_MATERIAL: "solid" | "frosted" = "frosted";

// Open questions from the rc.2 visual review, built for an A/B. The first value
// is today's look and stays the default until the owner picks.
//  - DRAWER_BANDS: "panel" paints the instance drawer's sticky header and tab
//    band in the page panel colour; "sheet" gives them the drawer's own sheet
//    material, so there is no seam between the bands and the body.
//  - LIGHT_SCRIM: "cream" is the pale wash behind light-theme dialogs (the
//    instance drawer has a faint ink dim); "ink" gives both one stronger ink dim.
//  - MENU_TINT: "adaptive" lets menus and popovers start as clear as their
//    level allows; "dense" starts them denser, so a bright scene behind a
//    popover shows less through its text.
export const DRAWER_BANDS: "panel" | "sheet" = "panel";
export const LIGHT_SCRIM: "cream" | "ink" = "cream";
export const MENU_TINT: "adaptive" | "dense" = "adaptive";
