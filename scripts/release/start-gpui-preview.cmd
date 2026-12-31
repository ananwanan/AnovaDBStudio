@echo off
setlocal
if not exist "%SystemRoot%\System32\VCRUNTIME140.dll" (
  echo Microsoft Visual C++ v14 x64 Runtime is required.
  echo Download from https://aka.ms/vc14/vc_redist.x64.exe
  pause
  exit /b 1
)
if not exist "%SystemRoot%\System32\icuuc.dll" (
  echo This preview requires a recent Windows x64 system with ICU support.
  pause
  exit /b 1
)
start "" "%~dp0anovadbstudio-gpui.exe" --profile-dir "%~dp0profile"
