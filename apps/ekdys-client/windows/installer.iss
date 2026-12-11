[Setup]
AppId=com.benfach.ekdys.client
AppName=Ekdys
AppVersion={#ProductVersion}
VersionInfoTextVersion={#ProductVersion}
AppPublisher=Ekdys
AppPublisherURL=https://github.com/verloren-droom/Ekdys
DefaultDirName={localappdata}\Programs\Ekdys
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

[Files]
Source: "{#BundleDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Ekdys"; Filename: "{app}\Ekdys.exe"; WorkingDir: "{app}"

[Run]
Filename: "{app}\Ekdys.exe"; Description: "{cm:LaunchProgram,Ekdys}"; Flags: nowait postinstall skipifsilent

[Code]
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
