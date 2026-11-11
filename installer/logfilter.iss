; 日志过滤的安装向导。
; AppId 必须保持不变，再次安装才会识别为同一程序并覆盖原目录里的文件。

#define MyAppName "LogFilter"
#define MyAppVersion "0.1.0"
#define MyAppExeName "logfilter.exe"

[Setup]
AppId={{7C4E9A21-5B38-4F6D-A1E0-8D2F6C0B93A4}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=logfilter
VersionInfoVersion=0.1.0.0
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
DisableWelcomePage=no
OutputDir=..\dist
OutputBaseFilename=LogFilter
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=lowest
UsePreviousAppDir=yes
DirExistsWarning=auto
CloseApplications=yes
CloseApplicationsFilter=logfilter.exe
RestartApplications=no
UninstallDisplayName={#MyAppName}
SetupLogging=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "chinesesimplified"; MessagesFile: "ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加图标："; Flags: checkedonce

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "启动{#MyAppName}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurPageChanged(CurPageID: Integer);
var
  Dir: String;
begin
  if CurPageID = wpSelectDir then
  begin
    Dir := RemoveBackslashUnlessRoot(WizardForm.DirEdit.Text);
    { 以前装在「日志过滤」目录时，改到同级的 LogFilter，避免向导还停在中文路径。 }
    if ExtractFileName(Dir) = '日志过滤' then
      WizardForm.DirEdit.Text := AddBackslash(ExtractFilePath(Dir)) + 'LogFilter';
  end;
end;
