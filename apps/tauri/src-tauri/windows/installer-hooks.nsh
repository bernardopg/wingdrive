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

!macro WINGDRIVE_STOP_DAEMON
  ; Finds every daemon of this folder, named instances included, asks the default one to shut
  ; down cleanly, and ends the ones still running after 15 seconds. Exits with 1 when one was
  ; running, so the daemon starts again after the install. It looks before `wing stop`: a
  ; daemon that `wing stop` had already ended was not found, and did not start again.
  ;
  ; The installer is a 32-bit program, so $SYSDIR starts the 32-bit PowerShell, where
  ; Get-Process leaves Path empty for a 64-bit process and matched no daemon. Win32_Process
  ; reports ExecutablePath to either.
  nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$$found = 0; $$daemons = @(Get-CimInstance Win32_Process | Where-Object { $$_.Name -eq 'wing-daemon.exe' -and $$_.ExecutablePath -eq '$INSTDIR\wing-daemon.exe' }); if ($$daemons.Count -gt 0) { $$found = 1; if (Test-Path '$INSTDIR\wing.exe') { & '$INSTDIR\wing.exe' stop | Out-Null }; foreach ($$daemon in $$daemons) { $$p = Get-Process -Id $$daemon.ProcessId -ErrorAction SilentlyContinue; if ($$p -and -not $$p.WaitForExit(15000)) { $$p.Kill(); $$p.WaitForExit(5000) | Out-Null } } }; exit $$found"`
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "WingDriveDaemon"
    ; Name of the task before the rename.
    !insertmacro WINGDRIVE_REMOVE_DAEMON_TASK "SpacedriveDaemon"
    ; `schtasks /End` returns before the daemon exits, and Windows does not let the uninstaller
    ; delete a running program or the libraries it loaded: wing-daemon.exe and its DLLs stayed
    ; behind. A daemon the app started, with "Keep running in the background" on, blocked them
    ; the same way.
    !insertmacro WINGDRIVE_STOP_DAEMON
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  StrCpy $WingDriveDaemonStopped 0
  ${If} ${FileExists} "$INSTDIR\wing-daemon.exe"
    ; Close the app first: it would start the daemon again once it lost it.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    !insertmacro WINGDRIVE_STOP_DAEMON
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
