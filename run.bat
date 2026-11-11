@echo off
setlocal
cd /d "%~dp0"

set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
if exist "%TEMP%\as-only\as.exe" set "PATH=%TEMP%\as-only;%PATH%"
set "PATH=%~dp0tools;%PATH%"

where cargo >nul 2>&1
if errorlevel 1 goto :no_cargo

echo 正在编译发布版...
cargo build --release
if errorlevel 1 goto :build_failed

echo 正在启动...
start "" "%~dp0target\release\logfilter.exe"
goto :done

:no_cargo
echo 未找到 cargo。请先安装 Rust。
goto :done

:build_failed
echo 编译失败。如果程序正在运行，请先关闭再重试。
goto :done

:done
echo.
pause
endlocal
