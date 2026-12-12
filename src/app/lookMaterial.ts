// Look switches. The owner chose the deep light glass and the frosted content
// panels after an A/B (2026-12-11); the other values keep the earlier looks
// reachable. Lite, reduced transparency and high contrast ignore both.
//  - LIGHT_GLASS: "deep" gives the light glass shading, a darker edge, a
//    thicker lower rim and real shadows; "soft" is the earlier light glass.
//  - PANEL_MATERIAL: "frosted" makes the content pages' top-level panels
//    frosted glass like Home; "solid" is the earlier opaque panels.
export const LIGHT_GLASS: "soft" | "deep" = "deep";
export const PANEL_MATERIAL: "solid" | "frosted" = "frosted";
