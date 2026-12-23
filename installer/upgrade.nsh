; Shared by install and repair. Keep substitutions restricted to package files.
!macro PackageFiles ACTION
  !insertmacro ${ACTION} "sing-box.exe"
  !insertmacro ${ACTION} "libcronet.dll"
  !insertmacro ${ACTION} "xray.exe"
  !insertmacro ${ACTION} "rules\geoip-ru.srs"
  !insertmacro ${ACTION} "rules\geosite-category-ru.srs"
  !insertmacro ${ACTION} "README.txt"
  !insertmacro ${ACTION} "LICENSE"
  !insertmacro ${ACTION} "LICENSE-Xray.txt"
  !insertmacro ${ACTION} "GPL-3.txt"
  !insertmacro ${ACTION} "THIRD-PARTY.txt"
  !insertmacro ${ACTION} "SHA256SUMS.txt"
  !insertmacro ${ACTION} "Uninstall.exe"
  !insertmacro ${ACTION} "Leto.exe"
!macroend

!macro ProbeFile FILE
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    StrCpy $BusyFile "${FILE}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${FILE}" a
    IfErrors busy
    FileClose $0
  ${EndIf}
!macroend

!macro CheckUnlocked MODE
  retry_files:
  !insertmacro PackageFiles ProbeFile
  Goto ready
  busy:
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Файл «$BusyFile» занят или недоступен.$\r$\nЗакройте Лето и нажмите «Повтор». Подписки и настройки сохранятся." /SD IDCANCEL IDRETRY retry_files
    SetErrorLevel 4
    Abort "Файлы не изменены."
  ready:
!macroend

Function SkipOnUpgrade
  StrCmp $Updating 1 0 +2
  Abort
FunctionEnd

; A read-only /CHECKUPDATE uses the very same discovery path as setup.
; 10: older client, 11: same version, 12: absent, 13: newer client.
Function FindInstall
  StrCpy $WelcomeText "Мастер установит Лето ${VERSION} для текущего пользователя Windows."
  StrCpy $Updating 0
  ReadRegStr $Registered HKCU "${UNINST_KEY}" "InstallLocation"
  ${If} $IsolatedMode == 1
    ; Tests must supply /D=... and may never target the registered client.
    ${If} $INSTDIR == "$LOCALAPPDATA\Programs\Leto"
    ${OrIf} $INSTDIR == $Registered
      SetErrorLevel 7
      Abort
    ${EndIf}
  ${ElseIf} $Registered != ""
    ${If} ${FileExists} "$Registered\Leto.exe"
    ${OrIf} ${FileExists} "$Registered\Uninstall.exe"
      StrCpy $INSTDIR "$Registered"
      StrCpy $Updating 1
    ${EndIf}
  ${EndIf}
  Call ReadVersion
  ${If} $IsolatedMode == 1
    ${If} ${FileExists} "$INSTDIR\Leto.exe"
      StrCpy $Updating 1
    ${EndIf}
  ${EndIf}
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/CHECKUPDATE" $R1
  ${IfNot} ${Errors}
    SetErrorLevel $R8
    Quit
  ${EndIf}
  ${If} $Updating == 1
    StrCpy $NoIcons 1
    ${If} $R8 == 11
      StrCpy $WelcomeText "Лето ${VERSION} уже установлено.$\r$\n$\r$\nМастер восстановит файлы в той же папке:$\r$\n$INSTDIR$\r$\n$\r$\nПодписки, настройки и ярлыки сохранятся."
    ${Else}
      StrCpy $WelcomeText "Обновление Лето $PreviousVersion до ${VERSION}.$\r$\n$\r$\nПапка: $INSTDIR$\r$\n$\r$\nЗакройте Лето перед обновлением. Подписки, настройки и ярлыки сохранятся."
    ${EndIf}
  ${EndIf}
  ClearErrors
FunctionEnd

Function ReadVersion
  StrCpy $R8 12
  StrCpy $PreviousVersion ""
  IfFileExists "$INSTDIR\Leto.exe" 0 done
  ClearErrors
  GetDLLVersion "$INSTDIR\Leto.exe" $2 $3
  IfErrors done
  IntOp $4 $2 >> 16
  IntOp $5 $2 & 0xFFFF
  IntOp $6 $3 >> 16
  StrCpy $PreviousVersion "$4.$5.$6"
  IntCmpU $2 ${CLIENT_HIGH} low older newer
  low:
    IntCmpU $3 ${CLIENT_LOW} same older newer
  same:
    StrCpy $R8 11
    Return
  older:
    StrCpy $R8 10
    Return
  newer:
    StrCpy $R8 13
  done:
FunctionEnd

Function CheckDestination
  ; Prevent overlapping writes from parallel launches of the same installer.
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\LetoDesktop-Install") p .r0 ?e'
  Pop $1
  StrCpy $LockHandle $0
  ${If} $LockHandle == 0
  ${OrIf} $1 == 183
    SetErrorLevel 8
    Abort "Другая установка Лето уже запущена."
  ${EndIf}
  ${If} $Updating == 1
  ${AndIf} $IsolatedMode == 0
    StrCpy $INSTDIR "$Registered"
  ${EndIf}
  Call ReadVersion
  ${If} $R8 == 13
    MessageBox MB_OK|MB_ICONEXCLAMATION "Уже установлена более новая версия Лето ($PreviousVersion). Файлы не изменены." /SD IDOK
    SetErrorLevel 13
    Abort
  ${EndIf}
  ${If} $R8 == 12
  ${AndIf} ${FileExists} "$INSTDIR\Leto.exe"
    SetErrorLevel 9
    Abort "Не удалось определить версию Leto.exe. Файлы не изменены."
  ${EndIf}
  ClearErrors
FunctionEnd

; Stage on the destination volume. Renames below do not cross volumes.
Function StartStage
  ClearErrors
  CreateDirectory "$INSTDIR"
  IfErrors stage_fail
  GetTempFileName $Stage "$INSTDIR"
  IfErrors stage_fail
  Delete "$Stage"
  IfErrors stage_fail
  CreateDirectory "$Stage\new\rules"
  CreateDirectory "$Stage\old\rules"
  IfErrors stage_fail
  Return
  stage_fail:
    SetErrorLevel 5
    Abort "Недостаточно места или нет доступа к папке установки."
FunctionEnd

!macro ReplaceOne FILE
  StrCpy $BusyFile "${FILE}"
  IfFileExists "$Stage\new\${FILE}" 0 rollback
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    ClearErrors
    Rename "$INSTDIR\${FILE}" "$Stage\old\${FILE}"
    IfErrors rollback
  ${EndIf}
  Push "${FILE}"
  ClearErrors
  Rename "$Stage\new\${FILE}" "$INSTDIR\${FILE}"
  IfErrors rollback
!macroend

!macro DiscardFile FILE
  Delete "$Stage\new\${FILE}"
  Delete "$Stage\old\${FILE}"
!macroend
Function DiscardStage
  StrCmp $Stage "" done
  !insertmacro PackageFiles DiscardFile
  RMDir "$Stage\old\rules"
  RMDir "$Stage\old"
  RMDir "$Stage\new\rules"
  RMDir "$Stage\new"
  RMDir "$Stage"
  StrCpy $Stage ""
  ClearErrors
  done:
FunctionEnd

Function CommitFiles
  ClearErrors
  CreateDirectory "$INSTDIR\rules"
  IfErrors failed
  Push ""
  !insertmacro PackageFiles ReplaceOne
  drain:
    Pop $0
    StrCmp $0 "" 0 drain
  Call DiscardStage
  Return
  rollback:
    StrCpy $1 0
  restore:
    Pop $0
    StrCmp $0 "" restored
    ClearErrors
    ; If the staged file still exists it was never published.
    IfFileExists "$Stage\new\$0" +2
      Delete "$INSTDIR\$0"
    IfFileExists "$Stage\old\$0" 0 +2
      Rename "$Stage\old\$0" "$INSTDIR\$0"
    IfErrors 0 restore
    StrCpy $1 1
    Goto restore
  restored:
    StrCmp $1 0 failed
    StrCpy $2 $Stage
    StrCpy $Stage ""
    SetErrorLevel 15
    Abort "Восстановление не завершено. Резервные файлы оставлены в $2."
  failed:
    Call DiscardStage
    SetErrorLevel 5
    Abort "Ошибка замены файла $BusyFile. Прежние файлы сохранены."
FunctionEnd

Function .onInstFailed
  Call DiscardStage
FunctionEnd
