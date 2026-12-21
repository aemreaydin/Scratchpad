; Custom NSIS template for cargo-packager tailored to Scratchpad (stateful tray app).
; - Per-user install in $LOCALAPPDATA\Programs\Scratchpad (no UAC)
; - Graceful WM_APP_QUIT + --quit shutdown before file replacement/removal
; - Preserves user choice on HKCU\...\Run\Scratchpad across upgrades; deletes on uninstall
; - Preserves $LOCALAPPDATA\Scratchpad unless /PURGEDATA=1 is passed (with reparse-point guard)

!if "{{compression}}" == "off"
  SetCompress off
!else if "{{compression}}" == ""
  SetCompressor /SOLID lzma
!else
  SetCompressor /SOLID "{{compression}}"
!endif

Unicode true

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include x64.nsh

!define MANUFACTURER "{{manufacturer}}"
!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define VERSIONWITHBUILD "{{version_with_build}}"
!define SHORTDESCRIPTION "{{short_description}}"
!define INSTALLERICON "{{installer_icon}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define MAINBINARYSRCPATH "{{main_binary_path}}"
!define IDENTIFIER "{{identifier}}"
!define COPYRIGHT "{{copyright}}"
!define OUTFILE "{{out_file}}"
!define ARCH "{{arch}}"
!define PLUGINSPATH "{{additional_plugins_path}}"
!define UNINSTALLERSIGNCOMMAND "{{uninstaller_sign_cmd}}"
!define ESTIMATEDSIZE "{{estimated_size}}"
!define ALLOWDOWNGRADES "{{allow_downgrades}}"

!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define MANUPRODUCTKEY "Software\${MANUFACTURER}\${PRODUCTNAME}"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUNVALUE "Scratchpad"
!define SINGLE_INSTANCE_MUTEX "Local\Scratchpad.InstantWidget.SingleInstance.v1"
!define HOTKEY_WINDOW_CLASS "Scratchpad.HotkeyMessageWindow.v1"
!define WM_APP_QUIT 0x8005
!define SYNCHRONIZE 0x00100000
!define FILE_ATTRIBUTE_REPARSE_POINT 0x00000400
!define INVALID_FILE_ATTRIBUTES -1

Name "${PRODUCTNAME}"
BrandingText "${COPYRIGHT}"
OutFile "${OUTFILE}"
RequestExecutionLevel user

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "CompanyName" "${MANUFACTURER}"
VIAddVersionKey "FileDescription" "${SHORTDESCRIPTION}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!if "${PLUGINSPATH}" != ""
  !addplugindir "${PLUGINSPATH}"
!endif

!if "${UNINSTALLERSIGNCOMMAND}" != ""
  !uninstfinalize '${UNINSTALLERSIGNCOMMAND}'
!endif

!if "${INSTALLERICON}" != ""
  !define MUI_ICON "${INSTALLERICON}"
  !define MUI_UNICON "${INSTALLERICON}"
!endif

!define MUI_FINISHPAGE_NOAUTOCLOSE
!define MUI_FINISHPAGE_RUN "$INSTDIR\${MAINBINARYNAME}.exe"
!define MUI_FINISHPAGE_RUN_PARAMETERS "--start-hidden"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Var WasRunningBeforeInstall
Var RelaunchRequested
Var HadStartupEntryBeforeInstall
Var CreateDesktopIcon

!macro SetContext
  SetShellVarContext current
  ${If} ${RunningX64}
    !if "${ARCH}" == "x64"
      SetRegView 64
    !else if "${ARCH}" == "arm64"
      SetRegView 64
    !else
      SetRegView 32
    !endif
  ${EndIf}
!macroend

!macro CheckMutex UN
Function ${UN}IsScratchpadRunning
  System::Call 'kernel32::OpenMutexW(i ${SYNCHRONIZE}, i 0, w "${SINGLE_INSTANCE_MUTEX}") p.r0'
  ${If} $0 != 0
    System::Call 'kernel32::CloseHandle(p r0)'
    Push 1
  ${Else}
    Push 0
  ${EndIf}
FunctionEnd

Function ${UN}StopRunningScratchpad
  Push $0
  Push $1
  Push $2
  Push $3
  Push $4

  Call ${UN}IsScratchpadRunning
  Pop $0
  ${If} $0 == 0
    Push 1
    Goto done
  ${EndIf}

  ; Signal hidden hotkey host window via WM_APP_QUIT (retry lookup and post across startup/teardown).
  StrCpy $2 0 ; last post elapsed ms
  StrCpy $3 0 ; elapsed ms
  ${DoWhile} $3 < 5000
    ${If} $3 == 0
    ${OrIf} $2 >= 250
      System::Call 'user32::FindWindowExW(p 0, p 0, w "${HOTKEY_WINDOW_CLASS}", p 0) p.r1'
      ${If} $1 != 0
        System::Call 'user32::PostMessageW(p r1, i ${WM_APP_QUIT}, p 0, p 0) i.r4'
        ${If} $4 != 0
          StrCpy $2 0
        ${EndIf}
      ${EndIf}
    ${EndIf}
    Sleep 50
    IntOp $3 $3 + 50
    IntOp $2 $2 + 50
    Call ${UN}IsScratchpadRunning
    Pop $0
    ${If} $0 == 0
      Push 1
      Goto done
    ${EndIf}
  ${Loop}

  ; Fallback: invoke installed binary --quit if HWND was unavailable.
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --quit' $4
  ${EndIf}

  StrCpy $3 0
  ${DoWhile} $3 < 2000
    Call ${UN}IsScratchpadRunning
    Pop $0
    ${If} $0 == 0
      Push 1
      Goto done
    ${EndIf}
    Sleep 50
    IntOp $3 $3 + 50
  ${Loop}

  Push 0

done:
  Exch 5
  Pop $0
  Pop $4
  Pop $3
  Pop $2
  Pop $1
FunctionEnd
!macroend

!insertmacro CheckMutex ""
!insertmacro CheckMutex "un."

Function .onInit
  !insertmacro SetContext

  ${If} $INSTDIR == ""
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${PRODUCTNAME}"
    ReadRegStr $0 HKCU "${MANUPRODUCTKEY}" ""
    ${If} $0 != ""
      StrCpy $INSTDIR $0
    ${EndIf}
  ${EndIf}

  ; Optional desktop shortcut opt-in via /DESKTOP=1 (omitted by default on silent install).
  StrCpy $CreateDesktopIcon 0
  ${GetOptions} $CMDLINE "/DESKTOP=" $0
  ${IfNot} ${Errors}
    ${If} $0 == "1"
      StrCpy $CreateDesktopIcon 1
    ${EndIf}
  ${EndIf}

  ; Explicit relaunch flag from in-app updater (avoids race when parent exits before mutex check).
  StrCpy $RelaunchRequested 0
  ${GetOptions} $CMDLINE "/RELAUNCH=" $0
  ${IfNot} ${Errors}
    ${If} $0 == "1"
      StrCpy $RelaunchRequested 1
    ${EndIf}
  ${EndIf}

  ; Block silent downgrades when allowDowngrades is false.
  !if "${ALLOWDOWNGRADES}" == "false"
    ReadRegStr $0 HKCU "${UNINSTKEY}" "DisplayVersion"
    ${If} $0 != ""
      nsis_tauri_utils::SemverCompare "${VERSION}" $0
      Pop $1
      ${If} $1 == -1
        MessageBox MB_ICONSTOP|MB_OK "${PRODUCTNAME} $0 is already installed. Downgrading to ${VERSION} is blocked." /SD IDOK
        Abort
      ${EndIf}
    ${EndIf}
  !endif
FunctionEnd

Section Install
  Call IsScratchpadRunning
  Pop $WasRunningBeforeInstall

  ClearErrors
  ReadRegStr $0 HKCU "${RUNKEY}" "${RUNVALUE}"
  ${If} ${Errors}
    StrCpy $HadStartupEntryBeforeInstall 0
  ${Else}
    StrCpy $HadStartupEntryBeforeInstall 1
  ${EndIf}

  ; Reject symlink/reparse-point install dir BEFORE executing anything from $INSTDIR.
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR") i.r1'
  ${If} $1 <> ${INVALID_FILE_ATTRIBUTES}
    IntOp $2 $1 & ${FILE_ATTRIBUTE_REPARSE_POINT}
    ${If} $2 != 0
      MessageBox MB_ICONSTOP|MB_OK "Install directory is a symlink or reparse point and was rejected." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}

  ${If} $WasRunningBeforeInstall == 1
    Call StopRunningScratchpad
    Pop $0
    ${If} $0 == 0
      MessageBox MB_ICONSTOP|MB_OK "${PRODUCTNAME} is still running and could not close cleanly. Quit from the system tray and retry." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}

  SetOutPath "$INSTDIR"
  File "${MAINBINARYSRCPATH}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${MANUPRODUCTKEY}" "" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" "${ESTIMATEDSIZE}"

  CreateDirectory "$SMPROGRAMS\${PRODUCTNAME}"
  CreateShortCut "$SMPROGRAMS\${PRODUCTNAME}\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe" 0

  ${If} $CreateDesktopIcon == 1
    CreateShortCut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe" 0
  ${EndIf}

  ; Reconcile quoted HKCU\...\Run\Scratchpad ONLY if it was already enabled (never re-enable if user disabled it).
  ${If} $HadStartupEntryBeforeInstall == 1
    WriteRegStr HKCU "${RUNKEY}" "${RUNVALUE}" '"$INSTDIR\${MAINBINARYNAME}.exe" --start-hidden'
  ${EndIf}
SectionEnd

Function .onInstSuccess
  IfSilent 0 done
  ${If} $WasRunningBeforeInstall == 1
  ${OrIf} $RelaunchRequested == 1
    ExecShell "open" "$INSTDIR\${MAINBINARYNAME}.exe" "--start-hidden --post-update"
  ${EndIf}
done:
FunctionEnd

Function un.onInit
  !insertmacro SetContext
FunctionEnd

Section Uninstall
  Call un.StopRunningScratchpad
  Pop $0
  ${If} $0 == 0
    MessageBox MB_ICONSTOP|MB_OK "${PRODUCTNAME} is still running and could not close cleanly. Quit from the system tray and retry." /SD IDOK
    Abort
  ${EndIf}

  Delete "$INSTDIR\${MAINBINARYNAME}.exe"
  Delete "$INSTDIR\uninstall.exe"
  ; Remove install directory only when empty.
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${PRODUCTNAME}\${PRODUCTNAME}.lnk"
  RMDir "$SMPROGRAMS\${PRODUCTNAME}"
  Delete "$DESKTOP\${PRODUCTNAME}.lnk"

  DeleteRegValue HKCU "${RUNKEY}" "${RUNVALUE}"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "${MANUPRODUCTKEY}"

  ; Preserve %LOCALAPPDATA%\Scratchpad unless /PURGEDATA=1 is passed AND path is not a reparse point.
  ${GetOptions} $CMDLINE "/PURGEDATA=" $0
  ${IfNot} ${Errors}
    ${If} $0 == "1"
      System::Call 'kernel32::GetFileAttributesW(w "$LOCALAPPDATA\Scratchpad") i.r1'
      ${If} $1 <> ${INVALID_FILE_ATTRIBUTES}
        IntOp $2 $1 & ${FILE_ATTRIBUTE_REPARSE_POINT}
        ${If} $2 == 0
          RMDir /r "$LOCALAPPDATA\Scratchpad"
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
SectionEnd
