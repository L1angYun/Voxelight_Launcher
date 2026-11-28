; Voxelight Launcher NSIS fallback palette.
;
; The fallback installer is only shown when WebView2 is missing or when the
; user picks the classic installer in Voxelight Setup. It still paints a few
; native controls, so its colours live here instead of in page code.
;
; The light values mirror src/design/tokens.css:
;   VX_LIGHT_BG_BG    --bg-base / --world-ink   #f3f1eb
;   VX_LIGHT_TEXT_FG  --text-primary            #202328
;   VX_LIGHT_TEXT2_FG --text-secondary          #484c52
; The accent is the Windows fallback blue #0078D4, never the retired brand
; green. The dark values are the dormant VOXELIGHT_THEME_FOLLOW_SYSTEM
; skeleton from the R9 spec; they are unused until that switch is enabled.
;
; SetCtlColors, MUI_BGCOLOR and MUI_TEXTCOLOR take RGB hex strings without a
; leading '#'. The *_CR values are the COLORREF form (0x00BBGGRR) used by
; SendMessage. No other installer file may inline a colour literal;
; scripts/check-installer.mjs and src/design/installerPalette.test.ts enforce
; this. Run `npm test` after editing.

!define VX_LIGHT_BG_BG       "F3F1EB"
!define VX_LIGHT_TEXT_FG     "202328"
!define VX_LIGHT_TEXT2_FG    "484C52"
!define VX_ACCENT            "0078D4"

!define VX_DARK_BG_BG        "141516"
!define VX_DARK_TEXT_FG      "EEEDE9"
!define VX_DARK_TEXT2_FG     "B3B2AF"
!define VX_DARK_TEXT3_FG     "8F8F8B"
!define VX_DARK_FIELD_BG     "1C1D1F"
!define VX_DARK_TRACK_BG     "242527"
!define VX_DARK_HAIRLINE_BG  "2E2E2E"

; COLORREF mirrors (0x00BBGGRR).
!define VX_LIGHT_BG_CR       0x00EBF1F3
!define VX_LIGHT_TEXT_CR     0x00282320
!define VX_LIGHT_TEXT2_CR    0x00524C48
!define VX_ACCENT_CR         0x00D47800

!define VX_DARK_BG_CR        0x00161514
!define VX_DARK_TEXT_CR      0x00E9EDEE
!define VX_DARK_TEXT2_CR     0x00AFB2B3
!define VX_DARK_TEXT3_CR     0x008B8F8F
!define VX_DARK_FIELD_CR     0x001F1D1C
!define VX_DARK_TRACK_CR     0x00272524
!define VX_DARK_HAIRLINE_CR  0x002E2E2E

; Theme states. System means Windows high-contrast mode and always wins over
; the light/dark preference.
!define VX_THEME_LIGHT  0
!define VX_THEME_DARK   1
!define VX_THEME_SYSTEM 2

!define VX_PERSONALIZE_KEY "Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
