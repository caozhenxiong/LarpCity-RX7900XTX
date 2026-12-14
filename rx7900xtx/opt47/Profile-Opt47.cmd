@echo off
setlocal
title RX 7900 XTX - Opt47 AMD profile - Keep open until the game exits
set "PSModulePath=%SystemRoot%\System32\WindowsPowerShell\v1.0\Modules"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Launch-Opt47.ps1" -Rgp %*
set "rc=%errorlevel%"
if "%rc%"=="0" exit /b 0
:checkargs
if "%~1"=="" goto showerror
if /i "%~1"=="-CheckOnly" exit /b %rc%
shift
goto checkargs
:showerror
pause
exit /b %rc%
