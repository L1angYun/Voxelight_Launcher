; Voxelight Launcher classic NSIS pages.
;
; Every colour comes from VoxelightPalette.nsh so the light theme cannot drift
; from src/design/tokens.css. High-contrast mode is resolved before the theme
; and keeps native system colours and no baked-in artwork. The dark skeleton is
; dormant until VOXELIGHT_THEME_FOLLOW_SYSTEM is set to 1.
!include LogicLib.nsh
!include WinVer.nsh
!include Util.nsh
!include WinMessages.nsh
!include "${__FILEDIR__}\utils.nsh"
!include "${__FILEDIR__}\VoxelightPalette.nsh"

!ifndef VOXELIGHT_THEME_FOLLOW_SYSTEM
  !define VOXELIGHT_THEME_FOLLOW_SYSTEM 0
!endif

; WinMessages.nsh has no list-view colour messages.
!define /ifndef LVM_SETBKCOLOR      0x1001
!define /ifndef LVM_SETTEXTCOLOR    0x1024
!define /ifndef LVM_SETTEXTBKCOLOR  0x1026

; MUI uses these compile-time defaults before the first page is inserted.
; They are plain !defines so a second definition (for example in installer.nsi
; before this include) is a compile error instead of a silently ignored colour.
!define MUI_BGCOLOR   "${VX_LIGHT_BG_BG}"
!define MUI_TEXTCOLOR "${VX_LIGHT_TEXT_FG}"

!define VOXELIGHT_ART "${__FILEDIR__}\assets\scene.bmp"
!define VOXELIGHT_FONT_REGULAR "${__FILEDIR__}\assets\MiSans-Regular.ttf"
!define VOXELIGHT_FONT_SEMIBOLD "${__FILEDIR__}\assets\MiSans-Semibold.ttf"
!define VOXELIGHT_FR_PRIVATE 0x10

Var VoxelightArtHandle
Var VoxelightImage
Var VoxelightRun
Var VoxelightBodyFont
Var VoxelightSemiboldFont
Var VoxelightDisplayFont
Var VoxelightSmallFont
Var VoxelightRegularFontLoaded
Var VoxelightSemiboldFontLoaded
Var VoxelightInheritedHeaderFont
Var VoxelightTheme

!define MUI_CUSTOMFUNCTION_GUIINIT VoxelightGuiInit
; MUI_PAGE_FUNCTION_FULLWINDOW expands ${MUI_PAGE_UNINSTALLER_FUNCPREFIX} into the
; function names it defines, so the installer page prefixes must be set first.
; Every MUI_PAGE_* macro relies on MUI_PAGE_INIT for this; custom pages must do it
; themselves (calling MUI_PAGE_INIT here would re-run MUI_INTERFACE too early and
; clash with the MUI_ICON/MUI_HEADERIMAGE defines below).
!ifndef MUI_PAGE_UNINSTALLER_PREFIX
  !define MUI_PAGE_UNINSTALLER_PREFIX ""
!endif
!ifndef MUI_PAGE_UNINSTALLER_FUNCPREFIX
  !define MUI_PAGE_UNINSTALLER_FUNCPREFIX ""
!endif
!insertmacro MUI_PAGE_FUNCTION_FULLWINDOW

; High-contrast mode wins over the light/dark preference. The registry read is
; the same rule tao uses and only runs when the dormant switch is enabled.
!macro VoxelightResolveThemeBody
  StrCpy $VoxelightTheme ${VX_THEME_LIGHT}
  ${If} ${IsHighContrastModeActive}
    StrCpy $VoxelightTheme ${VX_THEME_SYSTEM}
  ${Else}
    !if ${VOXELIGHT_THEME_FOLLOW_SYSTEM} = 1
      ${If} ${AtLeastBuild} 17763
        ; Windows treats a missing AppsUseLightTheme value as light. ReadRegDWORD
        ; leaves $0 empty and sets the error flag when the value is absent, and
        ; an empty value compares equal to 0, so the error flag must gate this.
        ClearErrors
        ReadRegDWORD $0 HKCU "${VX_PERSONALIZE_KEY}" "AppsUseLightTheme"
        ${IfNot} ${Errors}
        ${AndIf} $0 = 0
          StrCpy $VoxelightTheme ${VX_THEME_DARK}
        ${EndIf}
      ${EndIf}
    !endif
  ${EndIf}
!macroend

Function VoxelightResolveTheme
  !insertmacro VoxelightResolveThemeBody
FunctionEnd

Function un.VoxelightResolveTheme
  !insertmacro VoxelightResolveThemeBody
FunctionEnd

; High contrast uses native colours and clears the baked header image. The
; dark frame only runs for VX_THEME_DARK, so DwmSetWindowAttribute is never
; called in high-contrast mode.
!macro VoxelightApplyFrameBody
  ${If} $VoxelightTheme = ${VX_THEME_SYSTEM}
    SetCtlColors $mui.Header.Text SYSCLR:8 SYSCLR:15
    SetCtlColors $mui.Header.SubText SYSCLR:8 SYSCLR:15
    SetCtlColors $mui.Header.Background "" SYSCLR:15
    SetCtlColors $mui.Header.Image "" SYSCLR:15
    SendMessage $mui.Header.Image ${STM_SETIMAGE} 0 0
    SetCtlColors $mui.Branding.Text SYSCLR:8 SYSCLR:15
  ${ElseIf} $VoxelightTheme = ${VX_THEME_DARK}
    SetCtlColors $HWNDPARENT ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
    SetCtlColors $mui.Header.Text ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
    SetCtlColors $mui.Header.SubText ${VX_DARK_TEXT2_FG} ${VX_DARK_BG_BG}
    SetCtlColors $mui.Header.Background "" ${VX_DARK_BG_BG}
    SetCtlColors $mui.Header.Image "" ${VX_DARK_BG_BG}
    SetCtlColors $mui.Branding.Text ${VX_DARK_TEXT3_FG} ${VX_DARK_BG_BG}
    SetCtlColors $mui.Line.Standard "" ${VX_DARK_HAIRLINE_BG}
    SetCtlColors $mui.Line.FullWindow "" ${VX_DARK_HAIRLINE_BG}
    ; Windows 10 build 18986 changed DWMWA_USE_IMMERSIVE_DARK_MODE from 19 to 20.
    ${If} ${AtLeastBuild} 18986
      System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4) i .r0'
    ${Else}
      System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 19, *i 1, i 4) i .r0'
    ${EndIf}
  ${EndIf}
!macroend

Function VoxelightApplyFrame
  !insertmacro VoxelightApplyFrameBody
FunctionEnd

Function un.VoxelightApplyFrame
  !insertmacro VoxelightApplyFrameBody
FunctionEnd

; The custom welcome/finish pages paint their own backgrounds and labels.
; High contrast leaves every control at the system default instead.
!macro VoxelightPaintControl HANDLE ROLE
  ${If} $VoxelightTheme = ${VX_THEME_LIGHT}
    !if "${ROLE}" == "TEXT"
      SetCtlColors ${HANDLE} ${VX_LIGHT_TEXT_FG} ${VX_LIGHT_BG_BG}
    !else if "${ROLE}" == "TEXT2"
      SetCtlColors ${HANDLE} ${VX_LIGHT_TEXT2_FG} ${VX_LIGHT_BG_BG}
    !else
      SetCtlColors ${HANDLE} ${VX_LIGHT_TEXT_FG} ${VX_LIGHT_BG_BG}
    !endif
  ${ElseIf} $VoxelightTheme = ${VX_THEME_DARK}
    !if "${ROLE}" == "TEXT2"
      SetCtlColors ${HANDLE} ${VX_DARK_TEXT2_FG} ${VX_DARK_BG_BG}
    !else
      SetCtlColors ${HANDLE} ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
    !endif
    !if "${ROLE}" == "CHECKBOX"
      ; A themed checkbox ignores the SetCtlColors text colour (NSIS bug #443),
      ; so it would draw black on the dark page. MUI2's Finish.nsh disables the
      ; control theme the same way. This is inside the dark branch only.
      System::Call 'UXTHEME::SetWindowTheme(p${HANDLE},w" ",w" ")'
    !endif
  ${EndIf}
!macroend

; Standard MUI pages only receive basic dark colours while the skeleton is
; switched on. High contrast never reaches these SetCtlColors calls.
Function VoxelightPageShow
  ${If} $VoxelightTheme = ${VX_THEME_DARK}
    FindWindow $0 "#32770" "" $HWNDPARENT
    ${If} $0 P<> 0
      SetCtlColors $0 ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.VoxelightPageShow
  ${If} $VoxelightTheme = ${VX_THEME_DARK}
    FindWindow $0 "#32770" "" $HWNDPARENT
    ${If} $0 P<> 0
      SetCtlColors $0 ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
    ${EndIf}
  ${EndIf}
FunctionEnd

; MUI declares $mui.InstFilesPage / .ProgressBar / .Log when its install-files
; page is inserted. The custom SHOW functions below are declared in this include
; first, so insert MUI's page interface here to make those handles known at
; compile time; the page insertion later skips its own guarded copy.
!insertmacro MUI_INSTFILESPAGE_INTERFACE

!macro VoxelightStyleInstFilesBody
  ${If} $VoxelightTheme = ${VX_THEME_DARK}
    ; MUI resolves these controls on the inner #32770 page in its own SHOW
    ; function before calling this custom SHOW function. Looking them up on
    ; $HWNDPARENT returns 0, so every message below would be a no-op.
    SendMessage $mui.InstFilesPage.ProgressBar ${PBM_SETBARCOLOR} 0 ${VX_ACCENT_CR}
    SendMessage $mui.InstFilesPage.ProgressBar ${PBM_SETBKCOLOR} 0 ${VX_DARK_TRACK_CR}
    SendMessage $mui.InstFilesPage.Log ${LVM_SETBKCOLOR} 0 ${VX_DARK_FIELD_CR}
    SendMessage $mui.InstFilesPage.Log ${LVM_SETTEXTCOLOR} 0 ${VX_DARK_TEXT_CR}
    SendMessage $mui.InstFilesPage.Log ${LVM_SETTEXTBKCOLOR} 0 ${VX_DARK_FIELD_CR}
    SetCtlColors $mui.InstFilesPage ${VX_DARK_TEXT_FG} ${VX_DARK_BG_BG}
  ${EndIf}
!macroend

Function VoxelightInstFilesShow
  !insertmacro VoxelightStyleInstFilesBody
FunctionEnd

Function un.VoxelightInstFilesShow
  !insertmacro VoxelightStyleInstFilesBody
FunctionEnd

Function VoxelightGuiInit
  Call VoxelightResolveTheme
  Call VoxelightApplyFrame
  InitPluginsDir
  ; High-contrast mode must not show the baked dark Massif artwork.
  ${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}
    File /oname=$PLUGINSDIR\voxelight-scene.bmp "${VOXELIGHT_ART}"
  ${EndIf}
  File /oname=$PLUGINSDIR\MiSans-Regular.ttf "${VOXELIGHT_FONT_REGULAR}"
  File /oname=$PLUGINSDIR\MiSans-Semibold.ttf "${VOXELIGHT_FONT_SEMIBOLD}"

  System::Call 'gdi32::AddFontResourceExW(w "$PLUGINSDIR\MiSans-Regular.ttf", i ${VOXELIGHT_FR_PRIVATE}, p 0) i .r0'
  StrCpy $VoxelightRegularFontLoaded $R0
  System::Call 'gdi32::AddFontResourceExW(w "$PLUGINSDIR\MiSans-Semibold.ttf", i ${VOXELIGHT_FR_PRIVATE}, p 0) i .r0'
  StrCpy $VoxelightSemiboldFontLoaded $R0

  CreateFont $VoxelightBodyFont "MiSans" 9 400
  CreateFont $VoxelightSemiboldFont "MiSans" 10 600
  CreateFont $VoxelightDisplayFont "MiSans" 22 600
  CreateFont $VoxelightSmallFont "MiSans" 8 400

  StrCpy $VoxelightInheritedHeaderFont $mui.Header.Text.Font
  SendMessage $mui.Header.Text ${WM_SETFONT} $VoxelightSemiboldFont 1
  SendMessage $mui.Header.SubText ${WM_SETFONT} $VoxelightBodyFont 1
  ; MUI writes $(^Branding) (the NSIS version line) in its own .onGUIInit.
  SendMessage $mui.Branding.Text ${WM_SETTEXT} 0 "STR:Voxelight Launcher"
  SendMessage $mui.Branding.Text ${WM_SETFONT} $VoxelightSmallFont 1
  SendMessage $mui.Button.Next ${WM_SETFONT} $VoxelightBodyFont 1
  SendMessage $mui.Button.Back ${WM_SETFONT} $VoxelightBodyFont 1
  SendMessage $mui.Button.Cancel ${WM_SETFONT} $VoxelightBodyFont 1
FunctionEnd

; MUI's uninstaller GUI init also writes the NSIS branding line.
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.VoxelightGuiInit
Function un.VoxelightGuiInit
  Call un.VoxelightResolveTheme
  Call un.VoxelightApplyFrame
  SendMessage $mui.Branding.Text ${WM_SETTEXT} 0 "STR:Voxelight Launcher"
FunctionEnd

Function .onGUIEnd
  ${If} $VoxelightArtHandle P<> 0
    ${NSD_FreeImage} $VoxelightArtHandle
    StrCpy $VoxelightArtHandle 0
  ${EndIf}
  ${If} $VoxelightDisplayFont P<> 0
    System::Call 'gdi32::DeleteObject(p $VoxelightDisplayFont)'
  ${EndIf}
  ${If} $VoxelightSmallFont P<> 0
    System::Call 'gdi32::DeleteObject(p $VoxelightSmallFont)'
  ${EndIf}
  ${If} $VoxelightSemiboldFont P<> 0
    System::Call 'gdi32::DeleteObject(p $VoxelightSemiboldFont)'
  ${EndIf}
  ${If} $VoxelightBodyFont P<> 0
    System::Call 'gdi32::DeleteObject(p $VoxelightBodyFont)'
  ${EndIf}
  ${If} $VoxelightInheritedHeaderFont P<> 0
    System::Call 'gdi32::DeleteObject(p $VoxelightInheritedHeaderFont)'
  ${EndIf}
  ${If} $VoxelightSemiboldFontLoaded <> 0
    System::Call 'gdi32::RemoveFontResourceExW(w "$PLUGINSDIR\MiSans-Semibold.ttf", i ${VOXELIGHT_FR_PRIVATE}, p 0)'
  ${EndIf}
  ${If} $VoxelightRegularFontLoaded <> 0
    System::Call 'gdi32::RemoveFontResourceExW(w "$PLUGINSDIR\MiSans-Regular.ttf", i ${VOXELIGHT_FR_PRIVATE}, p 0)'
  ${EndIf}
FunctionEnd

; Built-in MUI pages expose their controls as direct children of #32770.
Function VoxelightApplyDialogFonts
  Push $R5
  System::Call 'user32::GetWindow(pR4,i5)p.R5'
  voxelight_font_loop:
    ${If} $R5 P= 0
      Goto voxelight_font_done
    ${EndIf}
    SendMessage $R5 ${WM_SETFONT} $VoxelightBodyFont 1
    System::Call 'user32::GetWindow(pR5,i2)p.R5'
    Goto voxelight_font_loop
  voxelight_font_done:
  Pop $R5
FunctionEnd

Function PageWelcome
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}

  nsDialogs::Create 1044
  Pop $R4
  ${IfThen} $(^RTL) = 1 ${|} nsDialogs::SetRTL $(^RTL) ${|}
  !insertmacro VoxelightPaintControl $R4 BG

  ${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}
    ${NSD_CreateBitmap} 198u 0 117u 193u ""
    Pop $VoxelightImage
    ${NSD_SetStretchedImage} $VoxelightImage "$PLUGINSDIR\voxelight-scene.bmp" $VoxelightArtHandle
  ${EndIf}

  ${NSD_CreateLabel} 22u 16u 160u 16u "Voxelight"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightSemiboldFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT

  ${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}
    ${NSD_CreateLabel} 22u 37u 24u 2u ""
    Pop $R1
    SetCtlColors $R1 "" ${VX_ACCENT}
  ${EndIf}

  ${NSD_CreateLabel} 22u 48u 164u 52u "$(welcomeTitle)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightDisplayFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT

  ${NSD_CreateLabel} 22u 108u 162u 36u "$(welcomeDescription)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightBodyFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  ${NSD_CreateLabel} 22u 153u 164u 22u "$(currentUserNotice)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightSmallFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  ${NSD_CreateLabel} 22u 179u 164u 10u "$(installerSteps)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightSmallFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  Call muiPageLoadFullWindow
  ${NSD_SetFocus} $mui.Button.Next
  nsDialogs::Show
  Call muiPageUnloadFullWindow
  ${NSD_FreeImage} $VoxelightArtHandle
  StrCpy $VoxelightArtHandle 0
FunctionEnd

Function PageFinish
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}

  nsDialogs::Create 1044
  Pop $R4
  ${IfThen} $(^RTL) = 1 ${|} nsDialogs::SetRTL $(^RTL) ${|}
  !insertmacro VoxelightPaintControl $R4 BG

  ${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}
    ${NSD_CreateBitmap} 198u 0 117u 193u ""
    Pop $VoxelightImage
    ${NSD_SetStretchedImage} $VoxelightImage "$PLUGINSDIR\voxelight-scene.bmp" $VoxelightArtHandle
  ${EndIf}

  ${NSD_CreateLabel} 22u 16u 160u 16u "Voxelight"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightSemiboldFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT

  ${If} $VoxelightTheme <> ${VX_THEME_SYSTEM}
    ${NSD_CreateLabel} 22u 37u 24u 2u ""
    Pop $R1
    SetCtlColors $R1 "" ${VX_ACCENT}
  ${EndIf}

  ${NSD_CreateLabel} 22u 48u 164u 44u "$(finishTitle)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightDisplayFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT

  ${NSD_CreateLabel} 22u 101u 162u 32u "$(finishDescription)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightBodyFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  ${NSD_CreateCheckBox} 22u 140u 164u 18u "$(launchNow)"
  Pop $VoxelightRun
  SendMessage $VoxelightRun ${WM_SETFONT} $VoxelightBodyFont 1
  !insertmacro VoxelightPaintControl $VoxelightRun CHECKBOX

  ${NSD_CreateLabel} 22u 169u 164u 22u "$(dataRetention)"
  Pop $R1
  SendMessage $R1 ${WM_SETFONT} $VoxelightSmallFont 1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  GetDlgItem $R1 $HWNDPARENT 1
  SendMessage $R1 ${WM_SETTEXT} 0 "STR:$(^CloseBtn)"
  GetDlgItem $R1 $HWNDPARENT 3
  EnableWindow $R1 0
  GetDlgItem $R1 $HWNDPARENT 2
  EnableWindow $R1 0
  Call muiPageLoadFullWindow
  ${NSD_SetFocus} $VoxelightRun
  nsDialogs::Show
  Call muiPageUnloadFullWindow
  ${NSD_FreeImage} $VoxelightArtHandle
  StrCpy $VoxelightArtHandle 0
FunctionEnd

Function PageFinishLeave
  ${NSD_GetState} $VoxelightRun $R1
  ${If} $R1 = ${BST_CHECKED}
    Call RunMainBinary
  ${EndIf}
FunctionEnd

Function PageOptions
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}

  nsDialogs::Create 1018
  Pop $R4
  !insertmacro VoxelightPaintControl $R4 BG
  ${IfThen} $(^RTL) = 1 ${|} nsDialogs::SetRTL $(^RTL) ${|}
  !insertmacro MUI_HEADER_TEXT "$(optionsTitle)" "$(optionsDescription)"

  ${NSD_CreateLabel} 0 4u 100% 30u "$(dataRetention)"
  Pop $R1
  !insertmacro VoxelightPaintControl $R1 TEXT2

  ${NSD_CreateCheckBox} 0 52u 100% 18u "$(desktopShortcut)"
  Pop $DesktopShortcutCheckboxHandle
  !insertmacro VoxelightPaintControl $DesktopShortcutCheckboxHandle CHECKBOX
  SendMessage $DesktopShortcutCheckboxHandle ${BM_SETCHECK} $DesktopShortcutChecked 0

  ${NSD_CreateCheckBox} 0 79u 100% 18u "$(startMenuShortcut)"
  Pop $StartMenuShortcutCheckboxHandle
  !insertmacro VoxelightPaintControl $StartMenuShortcutCheckboxHandle CHECKBOX
  SendMessage $StartMenuShortcutCheckboxHandle ${BM_SETCHECK} $StartMenuShortcutChecked 0

  ${NSD_CreateLabel} 0 124u 100% 28u "$(currentUserNotice)"
  Pop $R2
  !insertmacro VoxelightPaintControl $R2 TEXT2

  Call VoxelightApplyDialogFonts
  ${NSD_SetFocus} $DesktopShortcutCheckboxHandle
  nsDialogs::Show
FunctionEnd

Function PageOptionsLeave
  SendMessage $DesktopShortcutCheckboxHandle ${BM_GETCHECK} 0 0 $DesktopShortcutChecked
  SendMessage $StartMenuShortcutCheckboxHandle ${BM_GETCHECK} 0 0 $StartMenuShortcutChecked

  StrCpy $NoDesktopShortcutMode 0
  StrCpy $NoShortcutMode 0
  ${If} $DesktopShortcutChecked = 0
    StrCpy $NoDesktopShortcutMode 1
  ${EndIf}
  ${If} $StartMenuShortcutChecked = 0
    StrCpy $NoShortcutMode 1
  ${EndIf}
FunctionEnd
