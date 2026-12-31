; Installs Farpane for one user, without admin rights. `build.ps1` compiles it
; and hands over Version, Files, Output and, with a certificate, Sign.
;
; An installed Farpane updates itself by starting a newer one of these as
;   /SILENT /SP- /NORESTART /UPDATE=1 /READY="<a file>" [/FOLDER="<its --folder>"]
; Setup makes the file once it runs, and Farpane ends only then, so that one that
; Windows blocks leaves it running. Setup waits for it to end, keeps the tasks of
; the last install, and starts the new Farpane.

#ifdef Test
  ; Beside a real Farpane, to try the installer out.
  #define Name "Farpane Test"
  #define Id "{{5F0B7C52-6E0C-4C0E-9C0B-7A4C3A7F9E11}"
#else
  #define Name "Farpane"
  #define Id "{{B8C1D3A4-2F57-4E0B-8C46-1D9E6A52F0C7}"
#endif

[Setup]
AppId={#Id}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=wapenshaw
VersionInfoVersion={#Version}
UninstallDisplayName={#Name}
UninstallDisplayIcon={app}\farpane.exe
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#Name}
DisableProgramGroupPage=yes
DisableDirPage=auto
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Setup asks to close Farpane, and never ends a session itself. `instance/windows.rs`
; makes the mutex.
AppMutex=Farpane-is-running
CloseApplications=no
SetupIconFile={#SourcePath}\..\crates\farpane\icons\farpane.ico
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
OutputDir={#Output}
OutputBaseFilename={#StringChange(Name, " ", "-")}-{#Version}-x64
#ifdef Sign
SignTool=farpane
SignedUninstaller=yes
#endif

[Tasks]
Name: desktop; Description: "Put Farpane on the desktop"; Flags: unchecked
#ifndef Test
; Only our own scheme. The one for vnc:// stays with whoever has it.
Name: links; Description: "Open farpane:// links with Farpane"; Flags: unchecked
#endif

[InstallDelete]
; FFmpeg's files have its version in their names.
Type: files; Name: "{app}\ffmpeg\*.dll"
; The license of the FFmpeg that was taken from elsewhere until 29 December 2026.
Type: files; Name: "{app}\ffmpeg\LICENSE.txt"

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs
#ifdef Test
; With it, Farpane keeps its Macs, log and passwords apart from those of the real one.
Source: "{#SourcePath}\test-edition.txt"; DestDir: "{app}"; Flags: ignoreversion
#endif

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\farpane.exe"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\farpane.exe"; Tasks: desktop

#ifndef Test
; `[Code]` takes it away again, and only if it is still ours. Farpane Test has none,
; so that it never takes over that of a real Farpane.
[Registry]
Root: HKCU; Subkey: "Software\Classes\farpane"; ValueType: string; ValueData: "URL:Farpane"; Tasks: links
Root: HKCU; Subkey: "Software\Classes\farpane"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Tasks: links
Root: HKCU; Subkey: "Software\Classes\farpane\DefaultIcon"; ValueType: string; ValueData: "{app}\farpane.exe,0"; Tasks: links
Root: HKCU; Subkey: "Software\Classes\farpane\shell\open\command"; ValueType: string; ValueData: """{app}\farpane.exe"" ""%1"""; Tasks: links
#endif

[Run]
Filename: "{app}\farpane.exe"; Description: "Start Farpane"; Flags: nowait postinstall skipifsilent
Filename: "{app}\farpane.exe"; Parameters: "{code:RestartArguments}"; Flags: nowait; Check: IsUpdate

[Code]
{ Farpane started Setup to update itself, and ends. }
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

{ The folder that the Farpane that asked for the update was given. }
function RestartArguments(Unused: String): String;
var
  Folder: String;
begin
  Folder := ExpandConstant('{param:FOLDER|}');
  Result := '';
  if Folder <> '' then
  begin
    { A backslash before the closing quote would take the quote with it. }
    if Folder[Length(Folder)] = '\' then
      Folder := Folder + '\';
    Result := '--folder "' + Folder + '"';
  end;
end;

#ifndef Test
{ Removes what opens farpane:// links, unless another program or another Farpane has
  taken them over since. }
procedure ForgetLinks;
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, 'Software\Classes\farpane\shell\open\command', '', Command) and
      (CompareText(Command, '"' + ExpandConstant('{app}\farpane.exe') + '" "%1"') = 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\farpane');
end;

{ A user who unticks the task on a later install wants them gone. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and not WizardIsTaskSelected('links') then
    ForgetLinks;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    ForgetLinks;
end;
#endif

{ An older Farpane may not understand the saved Macs of a newer one. }
function InitializeSetup: Boolean;
var
  Text: String;
  Installed, This: Int64;
  Waited: Integer;
begin
  Result := True;
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\' +
      ExpandConstant('{#Id}') + '_is1', 'DisplayVersion', Text) and
      StrToVersion(Text, Installed) and StrToVersion('{#Version}', This) and
      (ComparePackedVersion(Installed, This) > 0) then
  begin
    SuppressibleMsgBox('{#Name} ' + Text + ' is installed, which is newer than {#Version}. ' +
      'Uninstall it first if you want the older one.', mbError, MB_OK, IDOK);
    Result := False;
  end;
  if Result and IsUpdate then
  begin
    SaveStringToFile(ExpandConstant('{param:READY|}'), '', False);
    { Farpane ends now, which takes a moment. Setup looks at AppMutex only after this,
      and asks to close another Farpane that is still there, as it always does. }
    Waited := 0;
    while CheckForMutexes('Farpane-is-running') and (Waited < 300) do
    begin
      Sleep(100);
      Waited := Waited + 1;
    end;
  end;
end;
