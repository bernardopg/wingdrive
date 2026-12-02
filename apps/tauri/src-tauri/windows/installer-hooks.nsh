; Hooks for the NSIS installer that Tauri builds (bundle.windows.nsis.installerHooks).
;
; The desktop app registers the WingDriveDaemon scheduled task, which starts the daemon when the
; user logs in. The task lives in Task Scheduler, outside the install folder, so the uninstaller
; has to remove it. An update runs the uninstaller with /UPDATE and keeps the task: the new
; version installs to the same folder and the task still points at the right daemon.
;
; The daemon keeps running when the window is closed with "Keep running in the background" on,
; or when the scheduled task started it at login. Windows does not let the installer replace a
; running program, and NSIS skipped wing-daemon.exe without an error: a manual install over a
; running daemon reported success and left the old daemon in place. The installer stops the
; daemon first and starts it again through the task when it stopped one.

Var WingDriveDaemonStopped

!macro WINGDRIVE_REMOVE_DAEMON_TASK NAME
  nsExec::Exec '"$SYSDIR\schtasks.exe" /End /TN "${NAME}"'
  Pop $0
  nsExec::Exec '"$SYSDIR\schtasks.exe" /Delete /TN "${NAME}" /F'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "WingDriveDaemon"
    ; Name of the task before the rename.
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "SpacedriveDaemon"
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  StrCpy $WingDriveDaemonStopped 0
  ${If} ${FileExists} "$INSTDIR\wing-daemon.exe"
    ; Close the app first: it would start the daemon again once it lost it.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    ${If} ${FileExists} "$INSTDIR\wing.exe"
      ; Asks the default instance to shut down cleanly.
      nsExec::Exec '"$INSTDIR\wing.exe" stop'
      Pop $0
    ${EndIf}
    ; Waits for every daemon of this folder, named instances included, and ends the ones still
    ; running after 15 seconds. Sets the exit code to 1 when one was running.
    nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$found = 0; Get-Process wing-daemon -ErrorAction SilentlyContinue | Where-Object { $$_.Path -eq '$INSTDIR\wing-daemon.exe' } | ForEach-Object { $$found = 1; if (-not $$_.WaitForExit(15000)) { $$_.Kill(); $$_.WaitForExit(5000) | Out-Null } }; exit $$found"`
    Pop $0
    ${If} $0 == 1
      StrCpy $WingDriveDaemonStopped 1
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; An update started by the app restarts the app, and the app starts the daemon.
  ${If} $WingDriveDaemonStopped = 1
  ${AndIf} $UpdateMode <> 1
    nsExec::Exec '"$SYSDIR\schtasks.exe" /Run /TN "WingDriveDaemon"'
    Pop $0
  ${EndIf}
!macroend
