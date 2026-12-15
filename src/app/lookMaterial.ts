// Look switches. The owner chose the deep light glass and the frosted content
// panels after an A/B (2026-12-11); the other values keep the earlier looks
// reachable. Lite, reduced transparency and high contrast ignore both.
//  - LIGHT_GLASS: "deep" gives the light glass shading, a darker edge, a
//    thicker lower rim and real shadows; "soft" is the earlier light glass.
//  - PANEL_MATERIAL: "frosted" makes the content pages' top-level panels
//    frosted glass like Home; "solid" is the earlier opaque panels.
export const LIGHT_GLASS: "soft" | "deep" = "deep";
export const PANEL_MATERIAL: "solid" | "frosted" = "frosted";

// Chosen after a second A/B (2026-12-13), following the rc.2 visual review. The
// first value of each is the earlier look.
//  - DRAWER_BANDS: "panel" paints the instance drawer's sticky header and tab
//    band in the page panel colour; "sheet" gives them the drawer's own colour,
//    opaque, so the bands and the body read as one surface.
//  - LIGHT_SCRIM: "cream" is the pale wash behind light-theme dialogs (the
//    instance drawer has a faint ink dim); "ink" gives both one stronger ink dim.
//  - MENU_TINT: "adaptive" lets menus and popovers start as clear as their
//    level allows; "dense" starts them denser, so a bright scene behind a
//    popover shows less through its text.
export const DRAWER_BANDS: "panel" | "sheet" = "sheet";
export const LIGHT_SCRIM: "cream" | "ink" = "ink";
export const MENU_TINT: "adaptive" | "dense" = "dense";

// PROGRESS_FLOW: "merge" draws nearby dots into the head as fine accent
// threads. "drift" (the look before 0.7.0) floats dots across the unfilled groove.
export const PROGRESS_FLOW: "drift" | "merge" = "merge";

// INNER_MATERIAL: "layered" lets a segmented control's track inside a panel,
// rail or dialog take that surface's tint and lifts the selected item as a lit
// chip; "solid" (the look before 0.7.0) paints an opaque track and a flat grey
// mark, which clashed with some accent and ambient colours.
export const INNER_MATERIAL: "solid" | "layered" = "layered";
