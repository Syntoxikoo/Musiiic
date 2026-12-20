; MUSIIIC's Windows installer (Inno Setup 6): MUSIIIC.exe and musiiic-cli.exe in
; %LOCALAPPDATA%\Programs\MUSIIIC, that folder on the user's PATH, a Start menu
; shortcut and an uninstaller. No administrator rights needed.
;
;   iscc /DVersion=0.1.0 /DBinDir=app\target\release /O..\dist scripts\windows-installer.iss
;   -> dist\MUSIIIC-setup.exe

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\app\target\release"
#endif

[Setup]
; Never change AppId: Windows recognises updates and the uninstaller by it.
AppId={{B08942E2-7473-49A4-BD41-03319176D54D}
AppName=MUSIIIC
AppVersion={#Version}
AppPublisher=MUSIIIC
DefaultDirName={autopf}\MUSIIIC
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; tells open programs that PATH changed
ChangesEnvironment=yes
SetupIconFile=..\app\gui\assets\icon.ico
UninstallDisplayIcon={app}\MUSIIIC.exe
OutputBaseFilename=MUSIIIC-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=auto
; an update replaces the exes: MUSIIIC must not be running
CloseApplications=yes

[Languages]
; French or English after the system's language, without asking
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\MUSIIIC.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\musiiic-cli.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\MUSIIIC"; Filename: "{app}\MUSIIIC.exe"
Name: "{autodesktop}\MUSIIIC"; Filename: "{app}\MUSIIIC.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\MUSIIIC.exe"; Description: "{cm:LaunchProgram,MUSIIIC}"; Flags: nowait postinstall skipifsilent

[Registry]
; {app} on the user's PATH, unless it is there already (see NeedsAddPath)
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; \
    ValueData: "{olddata};{app}"; Check: NeedsAddPath(ExpandConstant('{app}'))

[Code]
const
  EnvKey = 'Environment';

function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

{ The uninstaller takes {app} back off the user's PATH. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Dir: string;
  P: Integer;
begin
  if CurUninstallStep <> usPostUninstall then
    exit;
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Path) then
    exit;
  Dir := ExpandConstant('{app}');
  Path := ';' + Path + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Path));
  if P = 0 then
    exit;
  Delete(Path, P, Length(Dir) + 1);
  { drop the leading and trailing ';' added above }
  Path := Copy(Path, 2, Length(Path) - 2);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path);
end;
