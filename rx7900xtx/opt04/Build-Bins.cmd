@echo off
setlocal
if not exist "%~dp0..\local\opt04\bins" mkdir "%~dp0..\local\opt04\bins"
cd /d "%~dp0..\local\opt04\bins" || exit /b 1
set "TEMP=%CD%"
set "TMP=%CD%"
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSPATH=%%i"
if not defined VSPATH exit /b 2
call "%VSPATH%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
for %%M in (0 1) do (
    "%WindowsSdkDir%bin\%WindowsSDKVersion%x64\dxc.exe" -T cs_6_6 -E main -HV 2021 -O3 -D MODE=%%M -Fo bins%%M.dxil "%~dp0WaveBins.hlsl" || exit /b 1
)
cl /nologo /std:c++20 /EHsc /O2 /W4 /Fe:Bench-Bins.exe "%~dp0Bench-Bins.cpp" || exit /b 1
