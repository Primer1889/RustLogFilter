@echo off
set "rc="
for %%A in (%*) do set "rc=%%~A"
if /i "%~1"=="-E" (
  type "%rc%"
  exit /b 0
)
echo 这个 gcc 只给 windres 预处理资源文件>&2
exit /b 1
