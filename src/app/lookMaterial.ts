// Look switches compared side by side before either becomes the default; today's
// look stays the default until then. Lite, reduced transparency and high contrast
// ignore both.
//  - LIGHT_GLASS: "soft" is the current light glass; "deep" gives it a darker
//    edge, a crisper rim and a real shadow.
//  - PANEL_MATERIAL: "solid" is the current opaque page panels; "frosted"
//    makes the content pages' top-level panels frosted glass like Home.
export const LIGHT_GLASS: "soft" | "deep" = "soft";
export const PANEL_MATERIAL: "solid" | "frosted" = "solid";
