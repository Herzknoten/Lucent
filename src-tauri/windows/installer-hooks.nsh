; WinGlass / WinGloss -> Lucent. The product name is part of the install folder and of the uninstall key, so this
; installer does not see an install under a former name as its own. It removes it here (the app copies the user's
; data on first start, see storage::db::migrate_legacy_data) and recreates the shortcuts that uninstall takes away,
; which an /UPDATE install (the auto-updater) would otherwise skip.
Var LegacyStartMenuLnk
Var LegacyDesktopLnk

!macro RETIRE_LEGACY_INSTALL NAME
  ReadRegStr $R9 SHCTX "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}" "InstallLocation"
  StrCpy $R8 $R9 1
  ${If} $R8 == "$\""
    StrCpy $R9 $R9 -1 1
  ${EndIf}
  ${If} $R9 != ""
  ${AndIf} $R9 != $INSTDIR
  ${AndIf} ${FileExists} "$R9\uninstall.exe"
    ${If} ${FileExists} "$SMPROGRAMS\${NAME}.lnk"
      StrCpy $LegacyStartMenuLnk 1
    ${EndIf}
    ${If} ${FileExists} "$DESKTOP\${NAME}.lnk"
      StrCpy $LegacyDesktopLnk 1
    ${EndIf}
    ; Silent: closes the running old app, keeps its %APPDATA% folder, removes its shortcuts and Run entry.
    ExecWait '"$R9\uninstall.exe" /S _?=$R9'
    Delete "$R9\uninstall.exe"
    RMDir "$R9"
  ${EndIf}
!macroend

; "Failed to kill Lucent": Tauri's own check (Restart Manager on lucent.exe) aborts when one copy will not shut down. Lucent runs
; helpers under the same name (the taskbar guardian, the Win-key hook), and they exit right as Lucent quits, so the
; check raced their exit. Close Lucent gracefully first (it restores the taskbar on WM_CLOSE, invariant 2), then wait
; up to 10 s for every lucent.exe to be gone before that check runs.
!macro WAIT_FOR_LUCENT_EXIT
  StrCpy $R7 0
  ${Do}
    ; find exits 0 while a lucent.exe is listed.
    nsExec::Exec 'cmd /c tasklist /FI "IMAGENAME eq ${MAINBINARYNAME}.exe" /NH | find /I "${MAINBINARYNAME}.exe"'
    Pop $R6
    ${If} $R6 != 0
      ${Break}
    ${EndIf}
    ${If} $R7 = 0
      nsExec::Exec 'taskkill /IM "${MAINBINARYNAME}.exe"'
      Pop $R6
    ${EndIf}
    Sleep 500
    IntOp $R7 $R7 + 1
  ${LoopUntil} $R7 >= 20
!macroend

!macro WAIT_FOR_NAMED_EXIT EXENAME
  StrCpy $R7 0
  ${Do}
    nsExec::Exec 'cmd /c tasklist /FI "IMAGENAME eq ${EXENAME}.exe" /NH | find /I "${EXENAME}.exe"'
    Pop $R6
    ${If} $R6 != 0
      ${Break}
    ${EndIf}
    ${If} $R7 = 0
      nsExec::Exec 'taskkill /IM "${EXENAME}.exe"'
      Pop $R6
    ${EndIf}
    Sleep 500
    IntOp $R7 $R7 + 1
  ${LoopUntil} $R7 >= 20
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro WAIT_FOR_LUCENT_EXIT
  StrCpy $LegacyStartMenuLnk 0
  StrCpy $LegacyDesktopLnk 0
  ; Lucent -> Herzbar (2.1.5-143): a Lucent still running is closed the same graceful way before its uninstaller runs.
  !insertmacro WAIT_FOR_NAMED_EXIT "lucent"
  !insertmacro RETIRE_LEGACY_INSTALL "Lucent"
  !insertmacro RETIRE_LEGACY_INSTALL "WinGloss"
  !insertmacro RETIRE_LEGACY_INSTALL "WinGlass"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $LegacyStartMenuLnk = 1
  ${AndIfNot} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  ${EndIf}
  ${If} $LegacyDesktopLnk = 1
  ${AndIfNot} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend
