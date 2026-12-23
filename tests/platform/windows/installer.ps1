# Verify the CI installer, including Restart Manager shutdown of the live client.
$ErrorActionPreference = 'Stop'

$installer = (Resolve-Path -LiteralPath (Join-Path 'client-artifact' $env:INSTALLER_FILE)).Path
$installDir = Join-Path $env:RUNNER_TEMP 'Ekdys 安装检查'
$executable = Join-Path $installDir 'Ekdys.exe'
$appKey = 'HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\App Paths\Ekdys.exe'
$startupKey = 'HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run'
$startupName = 'app.ekdys.client'
$startupCommand = '"' + $executable + '"'
$installArgs = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
function Get-EkdysStartupCommand {
  [Microsoft.Win32.Registry]::GetValue($startupKey, $startupName, $null)
}

function Invoke-EkdysInstaller($phase, $program, $arguments) {
  $log = Join-Path $env:GITHUB_WORKSPACE "ekdys-installer-$phase.log"
  $start = [Diagnostics.ProcessStartInfo]::new($program)
  foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
  $start.ArgumentList.Add("/LOG=$log")
  Write-Host "Windows installer phase: $phase"
  $process = [Diagnostics.Process]::Start($start)
  try {
    if (!$process.WaitForExit(90000)) {
      if (!$process.HasExited) {
        $process.Kill($true)
        if (!$process.WaitForExit(5000)) { throw "Could not stop the Windows installer phase $phase." }
      }
      throw "Windows installer phase $phase timed out. See the uploaded setup log."
    }
    if ($process.ExitCode -ne 0) {
      throw "Windows installer phase $phase exited with code $($process.ExitCode). See the uploaded setup log."
    }
    if ($phase -eq 'uninstall') { return }
    $directoryPage = Select-String -LiteralPath $log -SimpleMatch -Quiet 'Ekdys installation directory selection is available.'
    if ($directoryPage -ne ($phase -ne 'reinstall')) {
      throw "Unexpected directory selection behavior during $phase."
    }
    if (!(Select-String -LiteralPath $log -SimpleMatch -Quiet 'Installed Ekdys worker is ready.')) {
      throw "Windows installer phase $phase did not prepare worker isolation. See the uploaded setup log."
    }
    if ([Microsoft.Win32.Registry]::GetValue($appKey, '', $null) -ne $executable) {
      throw "Windows installer phase $phase did not register the selected directory in App Paths."
    }
  } finally {
    $process.Dispose()
  }
}

if ($null -ne (Get-EkdysStartupCommand)) {
  throw 'The Windows runner already has an Ekdys startup entry.'
}
$customArgs = $installArgs + "/DIR=$installDir"
Invoke-EkdysInstaller 'install' $installer $customArgs
# Simulate a deleted client with its installation record still present.
Remove-Item -LiteralPath $executable
Invoke-EkdysInstaller 'repair' $installer $customArgs
@'
import { findClient } from "./sdk/ts/tools/client.mjs";
import { realpath } from "node:fs/promises";
try {
  if (await findClient() !== await realpath(process.argv[2])) throw Error("Unexpected registered Ekdys client");
} catch (error) {
  console.error("::error::Windows preview discovery failed: " + error.message);
  process.exitCode = 1;
}
'@ | node --input-type=module - $executable
if ($LASTEXITCODE -ne 0) { throw 'Could not discover the installed Ekdys client for preview.' }
if ($null -ne (Get-EkdysStartupCommand)) {
  throw 'Installation enabled startup without user action.'
}
Push-Location 'apps/ekdys-client/build/windows/x64/runner/Release'
try {
  foreach ($file in Get-ChildItem -File -Recurse -Force) {
    $relative = Resolve-Path -LiteralPath $file.FullName -Relative
    $installed = Join-Path $installDir $relative
    if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath $installed).Hash) {
      throw "Installed file differs from the verified bundle: $relative"
    }
  }
} finally {
  Pop-Location
}
$cli = Join-Path $installDir 'ekdys-cli.exe'
$worker = Join-Path $installDir 'ekdys-worker.exe'
$accountTransport = Join-Path $env:RUNNER_TEMP 'account-transport'
$accountBridge = Join-Path $env:CARGO_TARGET_DIR "$env:RUST_TARGET/release/ekdys_desktop_bridge.lib"
cmake -S tests/platform/account/desktop -B $accountTransport "-DEKDYS_INSTALLED_CLI=$cli" "-DEKDYS_ACCOUNT_BRIDGE=$accountBridge"
if ($LASTEXITCODE -ne 0) { throw 'Could not configure the Windows account transport test.' }
cmake --build $accountTransport --config Release --parallel 2
if ($LASTEXITCODE -ne 0) { throw 'Could not build the Windows account transport test.' }
ctest --test-dir $accountTransport -C Release --output-on-failure
if ($LASTEXITCODE -ne 0) { throw 'Windows account transport, installed CLI admission, or credential storage failed.' }
$installedReceipt = Join-Path $installDir 'data/flutter_assets/assets/build-info.json'
$package = Get-Content -LiteralPath $installedReceipt -Raw | ConvertFrom-Json
$info = & $cli update build-info | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $info.target -cne $package.client.target -or
    $info.version -cne $package.client.version -or $info.flavor -cne 'reference') {
  throw 'Installed Windows CLI build information differs from the client.'
}
$channel = $env:RUST_CHANNEL
$gitTools = git --exec-path
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$openssl = @('openssl.exe', (Join-Path $gitTools '../../bin/openssl.exe'),
    (Join-Path $gitTools '../../../usr/bin/openssl.exe')) |
  ForEach-Object { Get-Command $_ -CommandType Application -ErrorAction SilentlyContinue } |
  Select-Object -First 1
if (!$openssl) {
  throw 'OpenSSL is required to generate disposable TLS fixtures.'
}
$env:EKDYS_TEST_INSTALLED_CLI = $cli
$env:EKDYS_TEST_OPENSSL = $openssl.Source
$env:EKDYS_TEST_ACCOUNT_WORKER = Join-Path $accountTransport 'installed/account-worker-test.exe'
try {
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-desktop-bridge --lib document::tests::
  if ($LASTEXITCODE -ne 0) { throw 'Windows document copy and conflict handling failed.' }
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-cli --test server_profile --test package_release --test package_updates --test peer_record
  if ($LASTEXITCODE -ne 0) { throw 'Installed Windows CLI server or plugin checks failed.' }
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-cli --lib -- plugin_library::tests:: plugin_library::storage::tests:: gui_frames::tests::
  if ($LASTEXITCODE -ne 0) { throw 'Windows CLI plugin storage, catalog, workspace lease or GUI frame tests failed.' }
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-peer --lib https::tests::real_tcp_short_timeouts_cancel_and_original_deadline_then_recover -- --exact
  if ($LASTEXITCODE -ne 0) { throw 'Windows TCP cancellation and deadline test failed.' }
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-server --lib -- net::listener::tests:: net::tests::wakeup_tests:: net::tests::socket_deadline_is_absolute_and_shutdown_interrupts startup_config::tests::
  if ($LASTEXITCODE -ne 0) { throw 'Windows server listener readiness or startup configuration test failed.' }
  rustup run $channel cargo test --release --locked --target $info.target -p ekdys-peer --test listener
  if ($LASTEXITCODE -ne 0) { throw 'Windows peer TLS admission, session, and transfer tests failed.' }
} finally {
  Remove-Item Env:EKDYS_TEST_INSTALLED_CLI, Env:EKDYS_TEST_OPENSSL, Env:EKDYS_TEST_ACCOUNT_WORKER
}
$flutter = Join-Path $env:GITHUB_WORKSPACE '.cache/client-ci/flutter/bin/flutter.bat'
$testReceipt = Join-Path $env:GITHUB_WORKSPACE 'apps/ekdys-client/assets/build-info.json'
$originalReceipt = [IO.File]::ReadAllBytes($testReceipt)
$env:EKDYS_TEST_INSTALLED_CLI = $cli
Push-Location 'apps/ekdys-client'
try {
  # Flutter tests load assets from the source tree. Use the exact
  # installed receipt so the bridge can verify the installed CLI.
  Copy-Item -LiteralPath $installedReceipt -Destination $testReceipt -Force
  & $flutter --suppress-analytics test --no-pub --plain-name 'public CLI' test/runtime_panel_test.dart
  if ($LASTEXITCODE -ne 0) { throw 'Windows public CLI bridge tests failed.' }
  & $flutter --suppress-analytics test --no-pub --plain-name 'a checked plugin folder can query updates and cancel' test/client_test.dart
  if ($LASTEXITCODE -ne 0) { throw 'Windows plugin update dialog test failed.' }
} finally {
  [IO.File]::WriteAllBytes($testReceipt, $originalReceipt)
  Pop-Location
  Remove-Item Env:EKDYS_TEST_INSTALLED_CLI
}
Write-Host 'Verify the installed CLI and isolated worker'
$fixture = (Resolve-Path 'tests/fixtures/plugins/widget-js').Path
$manifest = Get-Content -LiteralPath (Join-Path $fixture 'plugin.json') -Raw | ConvertFrom-Json
$report = & $cli inspect --json $fixture | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $report.name -cne $manifest.name -or $report.version -cne $manifest.version -or
    $report.sha256 -cnotmatch '^[0-9a-f]{64}$') {
  throw 'Installed Windows CLI could not inspect the shared plugin fixture.'
}
$archiveDirectory = Join-Path $env:RUNNER_TEMP 'Ekdys 插件检查'
$packed = node sdk/ts/dist/ekdys-plugin.mjs pack $fixture $archiveDirectory | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $packed.sha256 -cne $report.sha256) { throw 'Plugin SDK packaging failed.' }
$archive = Join-Path $archiveDirectory 'ekdys-plugin.tar.gz'
$archivedReport = & $cli inspect --json --archive $archive | ConvertFrom-Json
$archiveSha256 = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($LASTEXITCODE -ne 0 -or $archivedReport.name -cne $report.name -or
    $archivedReport.version -cne $report.version -or $archivedReport.sha256 -cne $report.sha256 -or
    $archivedReport.archiveSha256 -cne $archiveSha256 -or $packed.archiveSha256 -cne $archiveSha256) {
  throw 'The installed Windows CLI reported an incorrect archive identity.'
}
$verifiedFolder = & $cli inspect --json --sha256 $report.sha256 $fixture | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $verifiedFolder.sha256 -cne $report.sha256) {
  throw 'The installed Windows CLI did not verify the package folder.'
}
$verifiedArchive = & $cli inspect --json --archive --sha256 $report.sha256 --archive-sha256 $archiveSha256 $archive | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $verifiedArchive.sha256 -cne $report.sha256 -or
    $verifiedArchive.archiveSha256 -cne $archiveSha256) {
  throw 'The installed Windows CLI did not verify the plugin archive.'
}
$fingerprint = & $cli package fingerprint $fixture
if ($LASTEXITCODE -ne 0 -or $fingerprint -cne $report.sha256) {
  throw 'The installed Windows CLI reported an incorrect package fingerprint.'
}
$output = & $cli package verify $fixture $fingerprint
if ($LASTEXITCODE -ne 0 -or $output -cne 'package_verified') {
  throw 'The installed Windows CLI could not verify a package directory.'
}
$output = & $cli package verify $archive $fingerprint --archive $archiveSha256
if ($LASTEXITCODE -ne 0 -or $output -cne 'package_verified') {
  throw 'The installed Windows CLI could not verify a package archive.'
}
$diagnosticFile = Join-Path $env:RUNNER_TEMP 'Ekdys CLI stderr.txt'
function Assert-EkdysCliRejected($expectedDiagnostic, $cliArguments) {
  $output = & $cli @cliArguments 2> $diagnosticFile
  if ($LASTEXITCODE -eq 0 -or $null -ne $output -or
      (Get-Content -LiteralPath $diagnosticFile -Raw).Trim() -cne $expectedDiagnostic) {
    throw "The installed Windows CLI did not report $expectedDiagnostic."
  }
}
$wrongSha256 = '0' * 64
Assert-EkdysCliRejected 'package_reference_mismatch' @('inspect', '--json', '--sha256', $wrongSha256, $fixture)
Assert-EkdysCliRejected 'package_reference_mismatch' @('inspect', '--json', '--archive', '--sha256', $wrongSha256, '--archive-sha256', $archiveSha256, $archive)
Assert-EkdysCliRejected 'package_reference_mismatch' @('package', 'verify', $fixture, $wrongSha256)
$help = & $cli package install --help
if ($LASTEXITCODE -ne 0 -or ($help -join "`n") -notmatch 'package install local') {
  throw 'The installed Windows CLI did not expose package installation.'
}
$library = Join-Path $env:RUNNER_TEMP 'Ekdys 插件安装回归'
New-Item -ItemType Directory -Path $library | Out-Null
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = [Security.AccessControl.DirectorySecurity]::new()
$acl.SetOwner($user)
$acl.SetAccessRuleProtection($true, $false)
$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
    $user, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
Set-Acl -LiteralPath $library -AclObject $acl
$folderInstall = Join-Path $library '从目录安装'
$archiveInstall = Join-Path $library '从归档安装'
try {
  $shared = Join-Path $library '其他用户可读'
  New-Item -ItemType Directory -Path $shared | Out-Null
  $sharedAcl = Get-Acl -LiteralPath $shared
  $everyone = [Security.Principal.SecurityIdentifier]::new('S-1-1-0')
  $sharedAcl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
      $everyone, 'ReadAndExecute', 'Allow'))
  Set-Acl -LiteralPath $shared -AclObject $sharedAcl
  Assert-EkdysCliRejected 'package_destination_private_required' @('package', 'install', 'local', $fixture, (Join-Path $shared '拒绝'), $fingerprint)
  $linkedParent = Join-Path $env:RUNNER_TEMP 'Ekdys 插件安装链接'
  New-Item -ItemType Junction -Path $linkedParent -Target $library | Out-Null
  try {
    Assert-EkdysCliRejected 'package_destination_invalid' @('package', 'install', 'local', $fixture, (Join-Path $linkedParent '拒绝'), $fingerprint)
  } finally {
    [System.IO.Directory]::Delete($linkedParent)
  }
  if ((Test-Path -LiteralPath (Join-Path $shared '拒绝')) -or
      (Test-Path -LiteralPath (Join-Path $library '拒绝'))) {
    throw 'Rejected Windows install created a candidate.'
  }
  Assert-EkdysCliRejected 'package_reference_mismatch' @('package', 'install', 'local', $fixture, $folderInstall, $wrongSha256)
  if (Test-Path -LiteralPath $folderInstall) { throw 'Digest rejection left an install candidate.' }
  $output = & $cli package install local $fixture $folderInstall $fingerprint
  if ($LASTEXITCODE -ne 0 -or $output -cne 'package_published') { throw 'Could not install the plugin directory.' }
  $output = & $cli package install local $archive $archiveInstall $fingerprint --archive $archiveSha256
  if ($LASTEXITCODE -ne 0 -or $output -cne 'package_published') { throw 'Could not install the plugin archive.' }
  Assert-EkdysCliRejected 'package_destination_exists' @('package', 'install', 'local', $fixture, $folderInstall, $fingerprint)
  foreach ($destination in @($folderInstall, $archiveInstall)) {
    $output = & $cli package verify $destination $fingerprint
    if ($LASTEXITCODE -ne 0 -or $output -cne 'package_verified' -or
        !(Get-Item -LiteralPath (Join-Path $destination 'plugin.json')).IsReadOnly -or
        (Test-Path -LiteralPath (Join-Path $destination 'plugin.pending'))) {
      throw 'Installed plugin bytes or publication state are incorrect.'
    }
    $origin = Get-Content -LiteralPath (Join-Path $destination 'source.json') -Raw | ConvertFrom-Json
    if ($origin.sha256 -cne $fingerprint) { throw 'Installed plugin receipt differs from admitted bytes.' }
    $updates = & $cli package check-update $destination --sha256 $fingerprint | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $updates.status -cne 'plugin_update_unavailable') {
      throw 'The installed CLI could not read its selected package and receipt.'
    }
  }
} finally {
  Remove-Item -LiteralPath $library -Force -Recurse
}
$invalidArchive = Join-Path $env:RUNNER_TEMP 'Ekdys damaged archive.tar.gz'
[System.IO.File]::WriteAllBytes($invalidArchive, [byte[]](0x1f, 0x8b, 8, 0))
Assert-EkdysCliRejected 'package_archive_invalid' @('inspect', '--json', '--archive', $invalidArchive)
Assert-EkdysCliRejected 'package_archive_reference_mismatch' @('inspect', '--json', '--archive', '--sha256', $report.sha256, '--archive-sha256', $archiveSha256, $invalidArchive)
Assert-EkdysCliRejected 'package_archive_reference_mismatch' @('package', 'verify', $invalidArchive, $fingerprint, '--archive', $archiveSha256)
$junction = Join-Path $env:RUNNER_TEMP 'Ekdys plugin junction'
New-Item -ItemType Junction -Path $junction -Target $fixture | Out-Null
try {
  $diagnostic = (& $cli inspect --json $junction 2>&1) -join "`n"
  if ($LASTEXITCODE -eq 0 -or $diagnostic -notmatch 'package_directory_rejected') {
    throw 'Installed Windows CLI did not reject a package directory junction.'
  }
} finally {
  [System.IO.Directory]::Delete($junction)
}
$output = (& $worker 2>&1) -join "`n"
if ($LASTEXITCODE -ne 78 -or $output) { throw 'Installed Windows worker did not refuse execution without isolation.' }
$output = (& $cli widget-fixture $fixture 2>&1) -join "`n"
if ($LASTEXITCODE -ne 0 -or $output -notmatch 'state/view/action round trip completed') {
  throw "Installed Windows worker did not complete an isolated widget round trip: $output"
}
$global:LASTEXITCODE = 0
Add-Type -Path (Join-Path $PSScriptRoot 'EkdysWindow.cs')
function Wait-EkdysCondition($condition, $failure) {
  $deadline = [Diagnostics.Stopwatch]::StartNew()
  do {
    if (& $condition) { return }
    Start-Sleep -Milliseconds 50
  } while ($deadline.Elapsed.TotalSeconds -lt 10)
  throw $failure
}
function Measure-EkdysTitleBarIcon($window, $bar, $phase) {
  # Print only the test app's title bar. Do not capture the desktop.
  $image = [Drawing.Bitmap]::new($bar.Width, $bar.Height)
  try {
    $graphics = [Drawing.Graphics]::FromImage($image)
    try {
      $dc = $graphics.GetHdc()
      try { $painted = [EkdysWindow]::PrintWindow($window, $dc, 2) }
      finally { $graphics.ReleaseHdc($dc) }
    } finally { $graphics.Dispose() }
    if (!$painted) { throw "Could not capture the title bar ($phase)." }
    $image.Save((Join-Path $env:GITHUB_WORKSPACE "ekdys-titlebar-$phase.png"), [Drawing.Imaging.ImageFormat]::Png)
    if (!$bar.Maximized) {
      # Compare with the same window's frame, independent of the system color.
      $middle = $bar.Width -shr 1
      $y = $bar.Height -shr 1
      $top = $image.GetPixel($middle, 0).ToArgb()
      if ($image.GetPixel($bar.ToggleCenter, 0).ToArgb() -ne $top -or
          $image.GetPixel($bar.CloseCenter, 0).ToArgb() -ne $top -or
          $image.GetPixel($bar.LeftEdge, $y).ToArgb() -ne $image.GetPixel($bar.RightEdge, $y).ToArgb()) {
        throw "A title bar control painted over the window outline ($phase)."
      }
    }
    # The icon is vertically symmetric, including the divider endpoints.
    # Check the actual pixels without assuming a system color or scale.
    $colors = [Collections.Generic.HashSet[int]]::new()
    $surface = $image.GetPixel($bar.ToggleLeft + 1, $bar.ToggleTop + 1).ToArgb()
    $ink = 0
    for ($y = 1; $y -lt $bar.ToggleHeight - 1; ++$y) {
      $row = $bar.ToggleTop + $y
      $mirror = $bar.ToggleTop + $bar.ToggleHeight - 1 - $y
      for ($x = $bar.ToggleLeft + 1; $x -lt $bar.ToggleLeft + $bar.ToggleWidth - 1; ++$x) {
        $color = $image.GetPixel($x, $row).ToArgb()
        if ($color -ne $image.GetPixel($x, $mirror).ToArgb()) {
          throw "Asymmetric sidebar icon at ($x,$row) in $phase."
        }
        [void]$colors.Add($color)
        if ($color -ne $surface) { ++$ink }
      }
    }
    if ($colors.Count -lt 4) { throw "Missing or aliased sidebar icon ($phase)." }
    return $ink
  } finally { $image.Dispose() }
}
function Test-EkdysTitleBar($window, $phase) {
  Wait-EkdysCondition {
    [EkdysWindow]::Sidebar($window) -ne [IntPtr]::Zero
  } "No enabled title bar sidebar button ($phase)."
  $button = [EkdysWindow]::Sidebar($window)
  $bar = [EkdysWindow]::CheckTitleBar($window, $button)
  $initial = Measure-EkdysTitleBarIcon $window $bar $phase
  $before = [EkdysWindow]::Label($button)
  [EkdysWindow]::Click($button)
  Wait-EkdysCondition {
    [EkdysWindow]::Sidebar($window) -eq $button -and [EkdysWindow]::Label($button) -cne $before
  } "Sidebar did not toggle ($phase)."
  $toggled = Measure-EkdysTitleBarIcon $window $bar "$phase-toggled"
  if ($initial -eq $toggled) { throw "Sidebar icon did not change ($phase)." }
  [EkdysWindow]::Click($button)
  Wait-EkdysCondition {
    [EkdysWindow]::Sidebar($window) -eq $button -and [EkdysWindow]::Label($button) -ceq $before
  } "Sidebar did not toggle back ($phase)."
}
$launches = @()
$runtimeLogs = @(1, 2 | ForEach-Object { Join-Path $env:RUNNER_TEMP "ekdys-runtime-stderr-$_.txt" })
try {
  Write-Host 'Verify startup, single-instance activation and the bundled CLI session'
  # Hold the same lock as a starting instance that has yet to create its window.
  $created = $false
  $startupLock = [Threading.Mutex]::new($true, 'Local\app.ekdys.client', [ref]$created)
  try {
    if (!$created) { throw 'The Windows runner already has an Ekdys instance.' }
    $launches += Start-Process -FilePath $executable -WorkingDirectory $env:RUNNER_TEMP -RedirectStandardError $runtimeLogs[0] -PassThru
    if ($launches[0].WaitForExit(750)) {
      throw 'Ekdys exited before the starting instance released the lock or created a window.'
    }
    $launches += Start-Process -FilePath $executable -WorkingDirectory $env:RUNNER_TEMP -RedirectStandardError $runtimeLogs[1] -PassThru
  } finally {
    if ($created) { $startupLock.ReleaseMutex() }
    $startupLock.Dispose()
  }
  $deadline = [Diagnostics.Stopwatch]::StartNew()
  do {
    foreach ($launch in $launches) { $launch.Refresh() }
    $running = @($launches | Where-Object { !$_.HasExited })
    if ($running.Count -eq 0) { throw 'Both Ekdys launches exited without showing a window.' }
    if ($running.Count -eq 1 -and $running[0].MainWindowHandle -ne [IntPtr]::Zero) { break }
    Start-Sleep -Milliseconds 250
  } while ($deadline.Elapsed.TotalSeconds -lt 30)
  if ($running.Count -ne 1 -or $running[0].MainWindowHandle -eq [IntPtr]::Zero) {
    throw 'Concurrent Ekdys launches did not leave exactly one main window.'
  }
  $app = $running[0]
  $other = $launches | Where-Object { $_.Id -ne $app.Id }
  if ($other.ExitCode -ne 0) { throw 'The second Ekdys launch did not exit successfully.' }
  $window = $app.MainWindowHandle
  if (![EkdysWindow]::FitsMonitorWorkArea($window)) {
    throw 'The initial Ekdys window extends outside its monitor work area.'
  }
  $childQuery = "ParentProcessId = $($app.Id) AND Name = 'ekdys-cli.exe'"
  $packages = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Ekdys\plugin-library\packages'
  Wait-EkdysCondition {
    $children = @(Get-CimInstance Win32_Process -Filter $childQuery)
    $children.Count -eq 1 -and $children[0].ExecutablePath -ieq $cli -and
      (Test-Path -LiteralPath $packages -PathType Container)
  } 'The installed client did not start its bundled CLI with the plugin library under %APPDATA%\Ekdys.'
  $runtimeChild = Get-CimInstance Win32_Process -Filter $childQuery
  $runtime = Get-Process -Id $runtimeChild.ProcessId
  Test-EkdysTitleBar $window 'initial'
  [EkdysWindow]::SetMaximized($window, $true)
  Test-EkdysTitleBar $window 'maximized'
  [EkdysWindow]::SetMaximized($window, $false)
  Test-EkdysTitleBar $window 'restored'
  python -m scripts.checks.plugin_preview $executable
  if ($LASTEXITCODE -ne 0) { throw 'The independent preview failed while the main window was open.' }
  # Exercise the native minimized state and the hidden state used by the tray.
  foreach ($command in 6, 0) {
    if (![EkdysWindow]::ShowWindowAsync($window, $command)) {
      throw 'Could not change the Ekdys main window state.'
    }
    Wait-EkdysCondition {
      if ($command -eq 6) { [EkdysWindow]::IsIconic($window) }
      else { ![EkdysWindow]::IsWindowVisible($window) }
    } 'Ekdys did not enter the requested window state.'
    $reopen = Start-Process -FilePath $executable -WorkingDirectory $env:RUNNER_TEMP -PassThru
    $launches += $reopen
    if (!$reopen.WaitForExit(10000) -or $reopen.ExitCode -ne 0 -or $app.HasExited) {
      throw 'Reopening Ekdys did not reuse the existing instance.'
    }
    Wait-EkdysCondition {
      [EkdysWindow]::IsWindowVisible($window) -and ![EkdysWindow]::IsIconic($window)
    } 'Reopening Ekdys did not restore the existing window.'
  }
  $runtime.Refresh()
  if ($runtime.HasExited) { throw 'The installed CLI session ended during window reuse.' }
  # Seed the same current-user value the app writes when startup is enabled.
  [Microsoft.Win32.Registry]::SetValue($startupKey, $startupName, $startupCommand, 'String')
  # Reinstall without /DIR so the wizard must recover the previous custom path.
  Invoke-EkdysInstaller 'reinstall' $installer ($installArgs + '/LOGCLOSEAPPLICATIONS')
  if ((Get-EkdysStartupCommand) -cne $startupCommand) {
    throw 'Ekdys reinstall changed the existing startup entry.'
  }
  if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0) {
    throw 'The Windows installer did not close the running Ekdys app cleanly.'
  }
  if (!$runtime.WaitForExit(5000)) {
    throw 'Closing the installed client left its bundled CLI running.'
  }
  $uninstaller = Get-ChildItem -LiteralPath $installDir -Filter 'unins*.exe' -File
  Invoke-EkdysInstaller 'uninstall' $uninstaller.FullName $installArgs
  # Inno Setup's uninstaller removes its launcher from a second process.
  Wait-EkdysCondition {
    !(Test-Path -LiteralPath $uninstaller.FullName) -and
    !(Test-Path -LiteralPath $executable) -and
    !(Test-Path -LiteralPath $cli) -and
    !(Test-Path -LiteralPath $worker)
  } 'Ekdys uninstall did not remove the installed executables.'
  if ($null -ne [Microsoft.Win32.Registry]::GetValue($appKey, '', $null)) {
    throw 'Uninstall left the Ekdys App Paths entry.'
  }
  if ($null -ne (Get-EkdysStartupCommand)) {
    throw 'Uninstall left the startup entry for the removed executable.'
  }
} finally {
  foreach ($runtimeLog in $runtimeLogs) {
    if (Test-Path -LiteralPath $runtimeLog) {
      Get-Content -LiteralPath $runtimeLog -Tail 12 |
        Where-Object { $_ -match '^Ekdys plugin runtime: [a-z A-Z_]+ \([0-9]+\)$' }
    }
  }
  if ((Get-EkdysStartupCommand) -ceq $startupCommand) {
    Remove-ItemProperty -LiteralPath "Registry::$startupKey" -Name $startupName
  }
  foreach ($launch in $launches) {
    if (!$launch.HasExited) {
      $launch.Kill()
      if (!$launch.WaitForExit(5000)) { throw 'Could not stop the installed app.' }
    }
  }
}
