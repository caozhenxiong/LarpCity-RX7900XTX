@echo off
setlocal
if not exist "%~dp0..\local\opt05\halfgpu" mkdir "%~dp0..\local\opt05\halfgpu"
cd /d "%~dp0..\local\opt05\halfgpu" || exit /b 1
set "TEMP=%CD%"
set "TMP=%CD%"
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSPATH=%%i"
if not defined VSPATH exit /b 2
call "%VSPATH%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
"%WindowsSdkDir%bin\%WindowsSDKVersion%x64\dxc.exe" -T cs_6_0 -E main -O3 -Fo original.dxil "%~dp0HalfBits.hlsl" || exit /b 1
"%WindowsSdkDir%bin\%WindowsSDKVersion%x64\dxc.exe" -T cs_6_0 -E main -O3 -D OPT05=1 -Fo folded.dxil "%~dp0HalfBits.hlsl" || exit /b 1
cl /nologo /std:c++20 /EHsc /O2 /W4 /Fe:Bench-Half.exe "%~dp0..\opt03\Bench-Half.cpp" || exit /b 1
cl /nologo /std:c++20 /fp:precise /EHsc /O2 /W4 /WX /Fe:verify_nearest_even.exe "%~dp0verify_nearest_even.cpp" || exit /b 1
verify_nearest_even.exe > exhaustive.log || exit /b 1
Bench-Half.exe > generic.log || exit /b 1
"%WindowsSdkDir%bin\%WindowsSDKVersion%x64\dxc.exe" -T cs_6_0 -E main -O3 -D FOLDED=1 -Fo original.dxil "%~dp0HalfBits.hlsl" || exit /b 1
Bench-Half.exe > opt03.log || exit /b 1
