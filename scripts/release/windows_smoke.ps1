# Installs a Windows bundle, proves it runs, then proves it uninstalls.
#
# Usage: windows_smoke.ps1 -Kind nsis|msi -Installer <path> -DaemonSmoke <path to daemon_smoke.py>
#
# Tests the installed files rather than the build output, so a sidecar or DLL
# missing from the bundle fails here instead of on a user's machine.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('nsis', 'msi')][string]$Kind,
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$DaemonSmoke
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$workRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$installDir = Join-Path $workRoot "wingdrive-smoke-$Kind"
$dataDir = Join-Path $workRoot "wingdrive-smoke-$Kind-data"
$msiLog = Join-Path $workRoot "wingdrive-smoke-$Kind.log"
$daemonTask = 'WingDriveDaemon'
$installerPath = (Resolve-Path -LiteralPath $Installer).Path
# A daemon left running for the NSIS uninstall, which has to stop it to delete its files.
$uninstallDaemon = $null

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

namespace WingDriveSmoke {
    public static class Windows {
        delegate bool EnumWindowsProc(IntPtr window, IntPtr data);

        [DllImport("user32.dll")]
        static extern bool EnumWindows(EnumWindowsProc callback, IntPtr data);
        [DllImport("user32.dll")]
        static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")]
        static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern int GetWindowText(IntPtr window, StringBuilder text, int count);

        // Title of the first visible, titled top-level window the process owns, or null.
        public static string VisibleTitle(uint processId) {
            string found = null;
            EnumWindows((window, data) => {
                uint owner;
                GetWindowThreadProcessId(window, out owner);
                if (owner != processId || !IsWindowVisible(window)) return true;
                var text = new StringBuilder(256);
                GetWindowText(window, text, text.Capacity);
                if (text.Length == 0) return true;
                found = text.ToString();
                return false;
            }, IntPtr.Zero);
            return found;
        }
    }
}
'@

function Assert-ExitCode([int]$Code, [string]$Step) {
    # 3010 means the MSI succeeded and asks for a reboot.
    if ($Code -ne 0 -and $Code -ne 3010) {
        if (Test-Path -LiteralPath $msiLog) { Get-Content -LiteralPath $msiLog -Tail 40 | Write-Host }
        throw "$Step failed with exit code $Code"
    }
}

function Stop-InstalledProcesses {
    Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($installDir, [StringComparison]::OrdinalIgnoreCase) } |
        Where-Object { -not $uninstallDaemon -or $_.Id -ne $uninstallDaemon.Id } |
        ForEach-Object {
            $_.Kill()
            $_.WaitForExit(10000) | Out-Null
        }
}

function Uninstall-Bundle {
    if ($Kind -eq 'nsis') {
        $uninstaller = Join-Path $installDir 'uninstall.exe'
        if (Test-Path -LiteralPath $uninstaller) {
            $process = Start-Process -FilePath $uninstaller -ArgumentList '/S' -Wait -PassThru
            Assert-ExitCode $process.ExitCode 'NSIS uninstall'
        }
    } else {
        $process = Start-Process -FilePath 'msiexec.exe' -Wait -PassThru -ArgumentList @(
            '/x', "`"$installerPath`"", '/qn', '/norestart', '/l*v', "`"$msiLog`""
        )
        Assert-ExitCode $process.ExitCode 'MSI uninstall'
    }
}

# The NSIS uninstaller leaves its folder in this key, and the MSI's registry search then
# overrides INSTALLDIR with it. Start from a clean key so each bundle lands where asked.
Remove-Item -Path 'HKCU:\Software\WingDrive contributors' -Recurse -ErrorAction SilentlyContinue

Write-Host "Installing $installerPath into $installDir"
if ($Kind -eq 'nsis') {
    # NSIS reads /D literally, so it stays last and unquoted.
    $process = Start-Process -FilePath $installerPath -ArgumentList @('/S', "/D=$installDir") -Wait -PassThru
    Assert-ExitCode $process.ExitCode 'NSIS install'
} else {
    $process = Start-Process -FilePath 'msiexec.exe' -Wait -PassThru -ArgumentList @(
        '/i', "`"$installerPath`"", '/qn', '/norestart', "INSTALLDIR=`"$installDir`"", '/l*v', "`"$msiLog`""
    )
    Assert-ExitCode $process.ExitCode 'MSI install'
}

try {
    foreach ($expected in 'WingDrive.exe', 'wing-daemon.exe', 'wing.exe', 'wing-elevate.exe', 'avcodec-*.dll', 'libheif.dll', 'icons\128x128.png') {
        if (-not (Test-Path -Path (Join-Path $installDir $expected))) {
            Get-ChildItem -LiteralPath $installDir | Select-Object -ExpandProperty Name | Write-Host
            throw "$expected is missing from the $Kind install"
        }
    }
    Write-Host 'PASS: installed files are present'

    # This machine has the Visual C++ runtime in System32 and a fresh Windows does not, so
    # the programs starting here does not prove the bundle carries it.
    & python (Join-Path $PSScriptRoot 'windows_dlls.py') check $installDir
    if ($LASTEXITCODE -ne 0) { throw "The $Kind install lacks a Visual C++ runtime DLL" }

    $helper = Join-Path $installDir 'wing-elevate.exe'
    if ($env:WINGDRIVE_REQUIRE_AUTHENTICODE -eq 'true') {
        $packageSignature = Get-AuthenticodeSignature -LiteralPath $installerPath
        $helperSignature = Get-AuthenticodeSignature -LiteralPath $helper
        if ($packageSignature.Status -ne 'Valid' -or $helperSignature.Status -ne 'Valid' -or
            $packageSignature.SignerCertificate.Subject -ne $helperSignature.SignerCertificate.Subject) {
            throw "The $Kind helper must have a valid signature from the installer publisher"
        }
    }

    # Exercise the installed helper without an interactive UAC prompt on the runner.
    $probe = New-Item -ItemType Directory -Path (Join-Path $workRoot ([guid]::NewGuid().ToString()))
    try {
        $request = Join-Path $probe.FullName 'request.json'
        $response = Join-Path $probe.FullName 'response.json'
        @{ operation = @{ type = 'create_folder'; parent = $probe.FullName; name = 'proof' } } |
            ConvertTo-Json -Depth 3 | Set-Content -LiteralPath $request -Encoding utf8NoBOM
        & $helper --request $request --response $response
        if ($LASTEXITCODE -ne 0 -or
            (Get-Content -LiteralPath $response -Raw | ConvertFrom-Json).status.status -ne 'completed' -or
            -not (Test-Path -LiteralPath (Join-Path $probe.FullName 'proof') -PathType Container)) {
            throw "The $Kind administrator helper failed its local operation"
        }
    } finally {
        Remove-Item -LiteralPath $probe.FullName -Recurse -Force
    }

    & python $DaemonSmoke (Join-Path $installDir 'wing-daemon.exe')
    if ($LASTEXITCODE -ne 0) { throw 'The installed daemon failed its smoke test' }

    # Named instance and data directory, so this never touches a real library.
    New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
    $env:WINGDRIVE_DATA_DIR = $dataDir
    $env:WINGDRIVE_INSTANCE = "release-smoke-$Kind"
    $app = Start-Process -FilePath (Join-Path $installDir 'WingDrive.exe') -PassThru
    # The main window starts hidden and the frontend shows it once it has loaded, so a
    # visible "WingDrive" window proves the WebView rendered. MainWindowHandle would
    # also accept the single-instance plugin's hidden message window.
    $deadline = (Get-Date).AddSeconds(90)
    $title = $null
    while ((Get-Date) -lt $deadline) {
        if ($app.HasExited) { throw "WingDrive.exe exited with code $($app.ExitCode)" }
        $title = [WingDriveSmoke.Windows]::VisibleTitle([uint32]$app.Id)
        if ($title -like 'WingDrive*') { break }
        Start-Sleep -Seconds 1
    }
    if ($title -notlike 'WingDrive*') { throw 'WingDrive.exe showed no main window within 90 seconds' }
    Start-Sleep -Seconds 10
    if ($app.HasExited) { throw "WingDrive.exe exited after opening, with code $($app.ExitCode)" }
    if ([WingDriveSmoke.Windows]::VisibleTitle([uint32]$app.Id) -notlike 'WingDrive*') {
        throw 'The WingDrive main window closed within 10 seconds of opening'
    }
    Write-Host "PASS: installed app showed its main window ($title)"

    if ($Kind -eq 'nsis') {
        # With "Keep running in the background" on, the daemon outlives the window, and Windows
        # does not let an installer replace a running program. The installer has to stop the
        # daemon of its folder; before it did, a manual install over a running daemon reported
        # success and kept the old wing-daemon.exe.
        $daemon = Start-Process -FilePath (Join-Path $installDir 'wing-daemon.exe') -PassThru -WindowStyle Hidden `
            -ArgumentList @('--data-dir', "`"$dataDir-reinstall`"", '--instance', 'release-smoke-reinstall')
        Start-Sleep -Seconds 5
        if ($daemon.HasExited) { throw "The daemon for the reinstall check exited with code $($daemon.ExitCode)" }
        $process = Start-Process -FilePath $installerPath -ArgumentList @('/S', "/D=$installDir") -Wait -PassThru
        Assert-ExitCode $process.ExitCode 'NSIS install over a running daemon'
        if (-not $daemon.WaitForExit(1000)) { throw 'The NSIS installer left the running daemon in place' }
        Write-Host 'PASS: the NSIS installer stops a running daemon before it replaces it'
    }

    # The app registers this task when the daemon should start at login. The task lives in Task
    # Scheduler, outside the install folder, so the uninstaller has to remove it.
    $daemonPath = Join-Path $installDir 'wing-daemon.exe'
    & schtasks.exe /Create /TN $daemonTask /TR "`"$daemonPath`"" /SC ONCE /ST 23:59 /F | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Could not register the $daemonTask scheduled task" }

    if ($Kind -eq 'nsis') {
        # Windows does not let the uninstaller delete a running program or the libraries it
        # loaded. Before the uninstaller stopped the daemon, wing-daemon.exe and its DLLs stayed.
        $uninstallDaemon = Start-Process -FilePath $daemonPath -PassThru -WindowStyle Hidden `
            -ArgumentList @('--data-dir', "`"$dataDir-uninstall`"", '--instance', 'release-smoke-uninstall')
        Start-Sleep -Seconds 5
        if ($uninstallDaemon.HasExited) { throw "The daemon for the uninstall check exited with code $($uninstallDaemon.ExitCode)" }
    }
} finally {
    Stop-InstalledProcesses
    Uninstall-Bundle
}

# The NSIS uninstaller copies itself to a temporary folder and returns before it finishes.
$deadline = (Get-Date).AddSeconds(60)
$programs = 'WingDrive.exe', 'wing-daemon.exe' | ForEach-Object { Join-Path $installDir $_ }
while (($programs | Where-Object { Test-Path -LiteralPath $_ }) -and (Get-Date) -lt $deadline) {
    Start-Sleep -Seconds 1
}
if ($uninstallDaemon -and -not $uninstallDaemon.HasExited) {
    $uninstallDaemon.Kill()
    throw 'The NSIS uninstaller left the running daemon in place'
}
foreach ($program in $programs) {
    if (Test-Path -LiteralPath $program) {
        throw "$(Split-Path -Leaf $program) is still present after the $Kind uninstall"
    }
}
& schtasks.exe /Query /TN $daemonTask 2>$null | Out-Null
if ($LASTEXITCODE -eq 0) {
    & schtasks.exe /Delete /TN $daemonTask /F | Out-Null
    throw "The $daemonTask scheduled task is still registered after the $Kind uninstall"
}
Write-Host "PASS: $Kind bundle uninstalls cleanly"
# The schtasks query above fails when the task is gone, as it should; do not let its exit code
# become the script's.
exit 0
