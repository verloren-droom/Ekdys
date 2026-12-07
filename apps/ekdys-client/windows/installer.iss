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
