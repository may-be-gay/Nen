!macro copyNenRuntime name digest
  System::Call 'kernel32::CopyFileW(w "$INSTDIR\${name}", w "$PLUGINSDIR\legacy\${name}", i 1) i.r0'
  StrCmp $0 1 0 nenSkipAccounts
  ${StdUtils.HashFile} $0 "SHA2-256" "$PLUGINSDIR\legacy\${name}"
  StrCmp $0 "${digest}" 0 nenSkipAccounts
!macroend

!macro customInit
  Push $0
  Push $1
  ; electron-builder checks this capability flag before passing --keep-shortcuts.
  ; Repair it before uninstalling the old version, even when the desktop is offline.
  ${if} ${FileExists} "$INSTDIR\${UNINSTALL_FILENAME}"
  ${andIf} ${FileExists} "$INSTDIR\${APP_EXECUTABLE_FILENAME}"
    ReadRegStr $0 SHELL_CONTEXT "${INSTALL_REGISTRY_KEY}" "KeepShortcuts"
    ${if} $0 != "true"
      WriteRegStr SHELL_CONTEXT "${INSTALL_REGISTRY_KEY}" "KeepShortcuts" "true"
    ${endIf}
  ${endIf}
  ClearErrors

  ; The previous uninstaller removes Electron. Keep only the verified runtime
  ; in NSIS temporary storage, never the old UI, app.asar or any user files.
  IfFileExists "$INSTDIR\resources\app.asar" 0 nenSkipAccounts
  IfFileExists "$APPDATA\Nen\state.json" 0 nenSkipAccounts
  IfFileExists "$APPDATA\Nen\Local State" 0 nenSkipAccounts
  IfFileExists "$LOCALAPPDATA\Nen\Desktop\*.*" nenSkipAccounts
  ; Avoid copying the runtime if this user never saved a sign-in.
  IfFileExists "$APPDATA\Nen\*-token.bin" nenHaveAccounts
  FindFirst $0 $1 "$APPDATA\Nen\profiles\*"
  StrCmp $0 "" nenSkipAccounts
  nenFindAccount:
    StrCmp $1 "" nenAccountsScanned
    IfFileExists "$APPDATA\Nen\profiles\$1\*-token.bin" nenAccountsScanned
    FindNext $0 $1
    Goto nenFindAccount
  nenAccountsScanned:
  FindClose $0
  StrCmp $1 "" nenSkipAccounts
  nenHaveAccounts:
  ClearErrors
  InitPluginsDir
  CreateDirectory "$PLUGINSDIR\legacy\locales"
  CreateDirectory "$PLUGINSDIR\legacy\resources\app"
  ; Last published Windows x64 Nen (fea00fd).
  !insertmacro copyNenRuntime "Nen.exe" "6F887A0E6CE05822FE53675DB9F1B239680AAF6C6CE0F315E4F8A6B8EB2BE736"
  !insertmacro copyNenRuntime "ffmpeg.dll" "22E07BE5D900ECAD1FA47CBD9F783143AF0058E18793B4804B887253988273AC"
  !insertmacro copyNenRuntime "icudtl.dat" "9F48C7F9C7C94D516A14870707E910AB94D75AE640FF6842C4AF53276CD26EBE"
  !insertmacro copyNenRuntime "v8_context_snapshot.bin" "D11A9FFF344E9A6D067243EF85D4064716EA378098894F9A21BF8A1EECA66E53"
  !insertmacro copyNenRuntime "resources.pak" "EE5707E9409E76742E1DACDAE0EBBB3C567B8772CE5BBCB9785AA215F5784C22"
  !insertmacro copyNenRuntime "chrome_100_percent.pak" "AB7C4B7B6CB8832A31D44B95EC50CE52294F49422A3BDDE4E21968ECA2930CBE"
  !insertmacro copyNenRuntime "chrome_200_percent.pak" "30FA4A6E27C9FF2FB0F939F01158477E621A67D86E9ECB84CF11B3947DB8EB9D"
  !insertmacro copyNenRuntime "locales\en-US.pak" "23B271E8009BFA14783700CD0712B4ECAA5B8F2EA28A4D81AE1D7E05BC0C96B1"
  FileOpen $0 "$PLUGINSDIR\legacy\resources\app\package.json" w
  FileWrite $0 '{"name":"nen","productName":"Nen","main":"index.js"}'
  FileClose $0
  File "/oname=$PLUGINSDIR\legacy\resources\app\index.js" "${NEN_ACCOUNT_UPGRADE}"
  nenSkipAccounts:
  ClearErrors
  Pop $1
  Pop $0
!macroend

!macro customInstall
  ; The old app has now closed. Let it finish its last profile save first.
  ${if} ${FileExists} "$PLUGINSDIR\legacy\resources\app\index.js"
    nsExec::Exec /TIMEOUT=15000 '"$PLUGINSDIR\legacy\Nen.exe" --lang=en-US "--user-data-dir=$APPDATA\Nen"'
    Pop $0
    ClearErrors
  ${endIf}

  ; Stage a missing shortcut locally. If the desktop stays offline, Nen can
  ; finish the copy on launch. Never replace an existing or customized link.
  !ifndef DO_NOT_CREATE_DESKTOP_SHORTCUT
    ${ifNot} ${isNoDesktopShortcut}
    ${andIfNot} ${FileExists} "$newDesktopLink"
      Push $0
      Push $1
      StrCpy $0 "$INSTDIR\Nen-Desktop.lnk"
      CreateShortCut "$0" "$appExe" "" "$appExe" 0 "" "" "${APP_DESCRIPTION}"
      ${if} ${FileExists} "$0"
        WinShell::SetLnkAUMI "$0" "${APP_ID}"
        StrCpy $1 250
        nenRetryDesktopLink:
          StrCpy $newDesktopLink "$DESKTOP\${SHORTCUT_NAME}.lnk"
          ${if} "$DESKTOP" != ""
            System::Call 'kernel32::CopyFileW(w r0, w "$newDesktopLink", i 1) i'
            ${if} ${FileExists} "$newDesktopLink"
              Delete "$0"
              System::Call 'Shell32::SHChangeNotify(i 0x8000000, i 0, i 0, i 0)'
              Goto nenDesktopDone
            ${endIf}
          ${endIf}
          ${if} $1 <= 1000
            Sleep $1
            IntOp $1 $1 * 2
            Goto nenRetryDesktopLink
          ${endIf}
      ${endIf}
      nenDesktopDone:
      Pop $1
      Pop $0
      ClearErrors
    ${endIf}
  !endif

  ; Explorer can belong to another Windows user. Restart a standard user's
  ; update in the account that installed it. Keep the shell launch for elevated setup.
  ${if} ${Silent}
  ${andIf} ${isUpdated}
  ${andIf} ${isForceRun}
  ${andIfNot} ${UAC_IsAdmin}
    ClearErrors
    Exec '"$appExe" --updated'
    ${if} ${Errors}
      SetErrorLevel 1
      Quit
    ${endIf}
    !insertmacro quitSuccess
  ${endIf}
!macroend
