@echo off
setlocal
cd /d "%~dp0"

set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
if exist "%TEMP%\as-only\as.exe" set "PATH=%TEMP%\as-only;%PATH%"
set "PATH=%~dp0tools;%PATH%"

where cargo >nul 2>&1
if errorlevel 1 goto :no_cargo

set "ISCC=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%ProgramFiles%\Inno Setup 6\ISCC.exe"
if not exist "%ISCC%" goto :no_inno

echo 正在编译发布版...
cargo build --release
if errorlevel 1 goto :build_failed

echo 正在生成安装包...
"%ISCC%" "installer\logfilter.iss"
if errorlevel 1 goto :package_failed

echo.
echo 安装包已生成：dist\LogFilter.exe
goto :done

:no_cargo
echo 未找到 cargo。请先安装 Rust。
goto :done

:no_inno
echo 未找到 Inno Setup 6。请先安装后再打包。
goto :done

:build_failed
echo 编译失败。如果程序正在运行，请先关闭再重试。
goto :done

:package_failed
echo 安装包生成失败。
goto :done

:done
echo.
pause
endlocal
