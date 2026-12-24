; Лето 0.9.5 per-user Windows x64 installer (NSIS 3, amd64-unicode, solid LZMA).
; No administrator privileges required to install (installs under %LOCALAPPDATA%\Programs\Leto).
; Build: makensis /WX /DSRC=<папка Leto-0.9> /DOUT=<путь к Leto-0.9.5-Setup.exe> installer\leto.nsi
Target amd64-unicode
Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!ifndef SRC
  !error "Pass /DSRC=<release folder>"
!endif
!ifndef OUT
  !define OUT "Leto-0.9.5-Setup.exe"
!endif
!define VERSION "0.9.5"
!define APPNAME "Лето"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LetoDesktop"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

Name "${APPNAME} ${VERSION}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Leto"
AllowSkipFiles off
BrandingText "Лето · Windows 10/11 x64"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1049 "ProductName" "Лето"
VIAddVersionKey /LANG=1049 "FileDescription" "Установщик VPN-клиента Лето ${VERSION} (x64)"
VIAddVersionKey /LANG=1049 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1049 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1049 "LegalCopyright" "GPL-3.0-or-later"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

Var IsolatedMode
Var NoIcons
Var Updating
Var Registered
Var PreviousVersion
Var WelcomeText
Var Stage
Var BusyFile
Var LockHandle
!getdllversion /Packed "${SRC}\Leto.exe" CLIENT_
!include "upgrade.nsh"

!define MUI_ICON "..\leto.ico"
!define MUI_UNICON "..\leto.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\Leto.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Запустить Лето после закрытия установщика"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Открыть краткую памятку (README.txt)"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_NOREBOOTSUPPORT

!define MUI_WELCOMEPAGE_TEXT "$WelcomeText"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${SRC}\GPL-3.txt"
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipOnUpgrade
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipOnUpgrade
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"

Function .onInit
  StrCpy $IsolatedMode "0"
  StrCpy $NoIcons "0"
  ${GetParameters} $R0
  ${GetOptions} $R0 "/NOICONS" $R1
  ${IfNot} ${Errors}
    StrCpy $NoIcons "1"
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "/ISOLATED" $R1
  ${IfNot} ${Errors}
    StrCpy $IsolatedMode "1"
  ${EndIf}
  Call FindInstall
FunctionEnd

Function un.onInit
  StrCpy $IsolatedMode "0"
  ${GetParameters} $R0
  ${GetOptions} $R0 "/ISOLATED" $R1
  ${IfNot} ${Errors}
    StrCpy $IsolatedMode "1"
  ${EndIf}
  !insertmacro CheckUnlocked "uninst"
FunctionEnd

Section "Лето ${VERSION} (клиент и ядра)" SecMain
  SectionIn RO
  Call CheckDestination
  !insertmacro CheckUnlocked "inst"
  Call StartStage
  SetOutPath "$Stage\new"
  File "${SRC}\Leto.exe"
  File "${SRC}\sing-box.exe"
  File "${SRC}\libcronet.dll"
  File "${SRC}\xray.exe"
  File "${SRC}\README.txt"
  File "${SRC}\LICENSE"
  File "${SRC}\LICENSE-Xray.txt"
  File "${SRC}\GPL-3.txt"
  File "${SRC}\THIRD-PARTY.txt"
  File "${SRC}\SHA256SUMS.txt"

  SetOutPath "$Stage\new\rules"
  File "${SRC}\rules\geoip-ru.srs"
  File "${SRC}\rules\geosite-category-ru.srs"
  SetOutPath "$INSTDIR"
  ClearErrors
  WriteUninstaller "$Stage\new\Uninstall.exe"
  IfErrors stage_error
  Call CommitFiles
  Goto committed
  stage_error:
    SetErrorLevel 5
    Abort "Ошибка подготовки файлов. Установленная версия не менялась."
  committed:

  ${If} $IsolatedMode == "0"
    ; Only migrate an existing Leto registration. Do not turn startup on
    ; for a new installation or alter Windows' disabled-app list.
    ReadRegStr $R1 HKCU "${RUN_KEY}" "LetoDesktop"
    StrCpy $R2 $R1 20 -20
    StrCpy $R3 $R1 1
    StrCpy $R4 '"$INSTDIR\Leto.exe" --startup'
    StrLen $R5 $R4
    ${If} $R2 == '\Leto.exe" --startup'
    ${AndIf} $R3 == '"'
    ${AndIf} $R5 <= 260
      WriteRegStr HKCU "${RUN_KEY}" "LetoDesktop" $R4
    ${EndIf}
    ClearErrors
    WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "Лето"
    WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Лето"
    WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\Leto.exe,0"
    WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
    IfErrors registry_error
    ReadRegStr $R2 HKCU "${UNINST_KEY}" "InstallLocation"
    ReadRegStr $R3 HKCU "${UNINST_KEY}" "DisplayVersion"
    StrCmp $R2 "$INSTDIR" 0 registry_error
    StrCmp $R3 "${VERSION}" 0 registry_error
    ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
    IntFmt $0 "0x%08X" $0
    WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
  ${EndIf}
  Goto registered
  registry_error:
    SetErrorLevel 6
    Abort "Файлы обновлены, но Windows не сохранила регистрацию. Повторите установку."
  registered:
SectionEnd

Section "Ярлык в меню «Пуск»" SecStartMenu
  ${If} $IsolatedMode == "0"
  ${AndIf} $NoIcons == "0"
    SetOutPath "$INSTDIR"
    CreateDirectory "$SMPROGRAMS\Лето"
    CreateShortcut "$SMPROGRAMS\Лето\Лето.lnk" "$INSTDIR\Leto.exe" "" "$INSTDIR\Leto.exe" 0
    CreateShortcut "$SMPROGRAMS\Лето\Удалить Лето.lnk" "$INSTDIR\Uninstall.exe"
  ${EndIf}
SectionEnd

Section "Ярлык на рабочем столе" SecDesktop
  ${If} $IsolatedMode == "0"
  ${AndIf} $NoIcons == "0"
    SetOutPath "$INSTDIR"
    CreateShortcut "$DESKTOP\Лето.lnk" "$INSTDIR\Leto.exe" "" "$INSTDIR\Leto.exe" 0
  ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "Нативный клиент Лето 0.9.5, проверенные ядра sing-box 1.14.9 и Xray 26.11.9, локальные наборы правил RU."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} "Добавить папку «Лето» в меню «Пуск» текущего пользователя."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Создать значок «Лето» на рабочем столе."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  !insertmacro CheckUnlocked "unsec"

  Delete "$INSTDIR\Leto.exe"
  Delete "$INSTDIR\sing-box.exe"
  Delete "$INSTDIR\libcronet.dll"
  Delete "$INSTDIR\xray.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\LICENSE-Xray.txt"
  Delete "$INSTDIR\GPL-3.txt"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\SHA256SUMS.txt"
  Delete "$INSTDIR\rules\geoip-ru.srs"
  Delete "$INSTDIR\rules\geosite-category-ru.srs"
  RMDir "$INSTDIR\rules"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ${If} $IsolatedMode == "0"
    ReadRegStr $R1 HKCU "${UNINST_KEY}" "InstallLocation"
    ; A stale uninstaller must never remove another copy's shortcuts or data.
    StrCmp $R1 "$INSTDIR" 0 keep
    Delete "$SMPROGRAMS\Лето\Лето.lnk"
    Delete "$SMPROGRAMS\Лето\Удалить Лето.lnk"
    RMDir "$SMPROGRAMS\Лето"
    Delete "$DESKTOP\Лето.lnk"
    ReadRegStr $R1 HKCU "${RUN_KEY}" "LetoDesktop"
    ${If} $R1 == '"$INSTDIR\Leto.exe" --startup'
      DeleteRegValue HKCU "${RUN_KEY}" "LetoDesktop"
      DeleteRegValue HKCU "${APPROVED_KEY}" "LetoDesktop"
    ${EndIf}
    ReadRegStr $R1 HKCU "${UNINST_KEY}" "InstallLocation"
    ${If} $R1 == "$INSTDIR"
      DeleteRegKey HKCU "${UNINST_KEY}"
    ${EndIf}
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Удалить также сохранённые подписки, настройки и кэш DNS этого пользователя?" /SD IDNO IDNO keep
    DeleteRegKey HKCU "Software\LetoDesktop"
    RMDir /r "$LOCALAPPDATA\LetoDesktop"
    keep:
  ${EndIf}
SectionEnd
