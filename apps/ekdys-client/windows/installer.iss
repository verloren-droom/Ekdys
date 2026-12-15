[Setup]
AppId=com.benfach.ekdys.client
AppName=Ekdys
AppVersion={#ProductVersion}
VersionInfoTextVersion={#ProductVersion}
AppPublisher=Ekdys
AppPublisherURL=https://github.com/verloren-droom/Ekdys
DefaultDirName={localappdata}\Programs\Ekdys
DisableDirPage=auto
UsePreviousAppDir=HasInstalledClient
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\Ekdys.exe
SetupIconFile=runner\resources\app_icon.ico
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[CustomMessages]
english.EkdysCloseFailed=Close Ekdys before continuing the installation.
chinesesimplified.EkdysCloseFailed=请先退出 Ekdys，再继续安装。

[Files]
Source: "{#BundleDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Ekdys"; Filename: "{app}\Ekdys.exe"; WorkingDir: "{app}"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\Ekdys.exe"; ValueType: string; ValueData: "{app}\Ekdys.exe"; Flags: uninsdeletevalue uninsdeletekeyifempty

[Run]
Filename: "{app}\Ekdys.exe"; Description: "{cm:LaunchProgram,Ekdys}"; Flags: nowait postinstall skipifsilent

[Code]
const
  QueryAndSynchronize = $101000;
  SessionEnded = $0016;
  CloseApplication = 1;

function GetWindowThreadProcessId(Window: HWND; var ProcessId: DWORD): DWORD;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function OpenProcess(Access: DWORD; Inherit: BOOL; ProcessId: DWORD): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function QueryFullProcessImageName(Process: THandle; Flags: DWORD; Image: string;
  var Size: DWORD): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: DWORD): DWORD;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';

function HasInstalledClient: Boolean;
var
  Directory: string;
begin
  { A stale uninstall record must not hide the directory picker. }
  Result := RegQueryStringValue(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#SetupSetting("AppId")}_is1',
    'Inno Setup: App Path', Directory) and (Directory <> '') and
    FileExists(AddBackslash(Directory) + 'Ekdys.exe');
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectDir then
    Log('Ekdys installation directory selection is available.');
end;

function PrepareToInstall(var NeedsRestart: Boolean): string;
var
  Window: HWND;
  Process: THandle;
  ProcessId, ConfirmedProcessId, Size: DWORD;
  Image: string;
begin
  Result := '';
  Window := FindWindowByClassName('EKDYS_MAIN_WINDOW');
  if (Window = 0) or (GetWindowThreadProcessId(Window, ProcessId) = 0) then
    Exit;
  Process := OpenProcess(QueryAndSynchronize, False, ProcessId);
  if Process = 0 then
    Exit;
  try
    Size := 32768;
    SetLength(Image, Size);
    if not QueryFullProcessImageName(Process, 0, Image, Size) then
      Exit;
    SetLength(Image, Size);
    if CompareText(Image, ExpandConstant('{app}\Ekdys.exe')) <> 0 then
      Exit;
    { Ask the selected installation's window to close and let it reap its CLI
      before Restart Manager snapshots files that are still open. }
    if (GetWindowThreadProcessId(Window, ConfirmedProcessId) <> 0) and
       (ConfirmedProcessId = ProcessId) then begin
      Log('Requesting shutdown of the selected Ekdys installation.');
      if not PostMessage(Window, SessionEnded, 1, CloseApplication) then begin
        Result := CustomMessage('EkdysCloseFailed');
        Exit;
      end;
    end;
    if WaitForSingleObject(Process, 10000) <> 0 then
      Result := CustomMessage('EkdysCloseFailed');
  finally
    CloseHandle(Process);
  end;
end;

procedure CurStepChanged(Step: TSetupStep);
var
  WorkerSetupCode: Integer;
begin
  if Step = ssPostInstall then begin
    Log('Preparing the installed Ekdys worker.');
    { ExecAndLogOutput launches the CLI without a console, including after
      Restart Manager has closed the old application and its runtime. }
    if ExecAndLogOutput(ExpandConstant('{app}\ekdys-cli.exe'), 'worker prepare-installation',
                        ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated,
                        WorkerSetupCode, nil) then begin
      if WorkerSetupCode <> 0 then
        Log('Ekdys worker isolation setup failed, leaving execution unavailable.')
      else
        Log('Installed Ekdys worker is ready.')
    end else
      Log('Ekdys worker isolation setup could not be started.');
  end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  StartupCommand: string;
begin
  if Step = usUninstall then begin
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run',
      'app.ekdys.client', StartupCommand) then
      if CompareText(StartupCommand, '"' + ExpandConstant('{app}\Ekdys.exe') + '"') = 0 then
        RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run',
          'app.ekdys.client');
  end;
end;
