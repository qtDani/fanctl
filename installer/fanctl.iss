; fanctl installer (Inno Setup 6). Build with installer\build.ps1, which compiles the
; release binaries, fetches the PawnIO setup and passes the version in.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{77FF34F2-599E-4764-8880-A12F26A00791}
AppName=fanctl
AppVersion={#AppVersion}
AppVerName=fanctl {#AppVersion}
AppPublisher=qtDani
AppPublisherURL=https://github.com/qtDani/fanctl
AppSupportURL=https://github.com/qtDani/fanctl/issues
AppUpdatesURL=https://github.com/qtDani/fanctl/releases
DefaultDirName={autopf}\fanctl
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=out
OutputBaseFilename=fanctl-{#AppVersion}-setup
SetupIconFile=out\fanctl.ico
UninstallDisplayIcon={app}\fanctl.exe
UninstallDisplayName=fanctl
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no

[Tasks]
Name: "pawnio"; Description: "Install PawnIO (the signed driver fanctl uses to reach the motherboard fan chip)"; Check: not PawnIOInstalled
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\target\release\fanctl.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\fanctl-service.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-GPL-2.0"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\LICENSE-GPL-3.0"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\LICENSE-MPL-2.0"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "redist\PawnIO_setup.exe"; Flags: dontcopy noencryption

[Icons]
Name: "{autoprograms}\fanctl"; Filename: "{app}\fanctl.exe"
Name: "{autodesktop}\fanctl"; Filename: "{app}\fanctl.exe"; Tasks: desktopicon

[Run]
; Re-register the service at this location (an older copy may point elsewhere), then start it.
Filename: "{app}\fanctl-service.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; StatusMsg: "Setting up the fan control service..."
Filename: "{app}\fanctl-service.exe"; Parameters: "install"; Flags: runhidden waituntilterminated; StatusMsg: "Starting the fan control service..."
Filename: "{app}\fanctl.exe"; Parameters: "--tray --no-apply"; Flags: nowait runasoriginaluser; Check: WizardSilent
Filename: "{app}\fanctl.exe"; Description: "Open fanctl"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/f /im fanctl.exe"; Flags: runhidden waituntilterminated; RunOnceId: "CloseApp"
; Stopping the service hands every fan back to the BIOS and the graphics driver.
Filename: "{app}\fanctl-service.exe"; Parameters: "uninstall"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveService"

[Registry]
; The tray's "start with Windows" entry, written by the app itself.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "fanctl"; Flags: uninsdeletevalue dontcreatekey

[Code]
function PawnIOInstalled: Boolean;
begin
  Result := FileExists(ExpandConstant('{commonpf64}\PawnIO\PawnIOLib.dll'));
end;

function ServiceStopped: Boolean;
var
  RC: Integer;
begin
  { "find" exits with 0 when the text is there; a missing service counts as stopped. }
  Result := Exec(ExpandConstant('{cmd}'), '/c sc.exe query fanctl | find "RUNNING" >nul', '', SW_HIDE, ewWaitUntilTerminated, RC) and (RC <> 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  RC, I: Integer;
begin
  Result := '';
  { Close the window and tray, and stop the service so its files can be replaced. }
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im fanctl.exe', '', SW_HIDE, ewWaitUntilTerminated, RC);
  Exec(ExpandConstant('{sys}\sc.exe'), 'stop fanctl', '', SW_HIDE, ewWaitUntilTerminated, RC);
  for I := 1 to 50 do
  begin
    if ServiceStopped then
      Break;
    Sleep(200);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  RC: Integer;
begin
  if (CurStep = ssInstall) and WizardIsTaskSelected('pawnio') then
  begin
    WizardForm.StatusLabel.Caption := 'Installing PawnIO...';
    ExtractTemporaryFile('PawnIO_setup.exe');
    if not Exec(ExpandConstant('{tmp}\PawnIO_setup.exe'), '-install -silent', '', SW_HIDE, ewWaitUntilTerminated, RC) or not PawnIOInstalled then
      MsgBox('PawnIO could not be installed (code ' + IntToStr(RC) + '). fanctl will still control the graphics card fans; ' +
             'for motherboard fans, install PawnIO from https://pawnio.eu and restart the fanctl service.', mbInformation, MB_OK);
  end;
end;
