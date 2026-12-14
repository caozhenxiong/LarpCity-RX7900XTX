@echo off
setlocal
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Recover-Opt47.ps1" %*
set "rc=%errorlevel%"
if "%~1"=="" pause
exit /b %rc%
