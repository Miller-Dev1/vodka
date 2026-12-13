@echo off
setlocal EnableExtensions
title Leonida VR setup for VODKA
rem ---------------------------------------------------------------------------
rem Leonida VR setup: makes a separate VR copy of a working VODKA folder and
rem puts the Leonida VR test build into it. Your original VODKA folder is not
rem changed. Uses only tools built into Windows 10/11 (curl, tar, certutil,
rem robocopy). Source and builds: https://github.com/Miller-Dev1/vodka
rem ---------------------------------------------------------------------------
set "REPO=Miller-Dev1/vodka"
set "BASEURL=https://github.com/%REPO%/releases/latest/download"
set "WORK=%TEMP%\leonida-vr-setup"

echo.
echo  Leonida VR setup for VODKA  (experimental test build)
echo  =====================================================
echo  This makes a COPY of your VODKA folder named "...-VR" and installs the
echo  VR build there. Your normal VODKA folder stays exactly as it is.
echo.

rem --- 1. Find the VODKA folder ---------------------------------------------
set "SRC="
if exist "%~dp0vodka.exe" if exist "%~dp0vodka-launcher.exe" set "SRC=%~dp0"
if defined SRC goto have_src
echo  Where is your working VODKA folder? (the one with vodka.exe and
echo  vodka-launcher.exe). Tip: drag the folder into this window, then Enter.
set /p "SRC=  VODKA folder: "
:have_src
set "SRC=%SRC:"=%"
if "%SRC:~-1%"=="\" set "SRC=%SRC:~0,-1%"
if not exist "%SRC%\vodka.exe" goto bad_src
if not exist "%SRC%\vodka-launcher.exe" goto bad_src
if not exist "%SRC%\shader-replace\" goto bad_src
set "DEST=%SRC%-VR"
echo.
echo  VODKA folder: %SRC%
echo  VR copy:      %DEST%
echo.

rem --- 2. Check the headset runtime -----------------------------------------
rem SteamVR headsets (MeganeX, Index, Beyond...) need SteamVR as the OpenXR
rem runtime; Rift S / Quest Link need the Oculus runtime.
set "XR="
for /f "tokens=2,*" %%a in ('reg query "HKLM\SOFTWARE\Khronos\OpenXR\1" /v ActiveRuntime 2^>nul ^| findstr /i ActiveRuntime') do set "XR=%%b"
if not defined XR goto no_runtime
echo  OpenXR runtime: %XR%
echo %XR% | findstr /i "steamvr" >nul && echo  That is SteamVR: right for the MeganeX and other SteamVR headsets.
echo %XR% | findstr /i "oculus" >nul && echo  That is Oculus: right for the Rift S and Quest Link.
echo  If it is not your headset's, change it: SteamVR - Settings - OpenXR -
echo  "Set SteamVR as OpenXR Runtime", or the Oculus app - Settings - General.
goto runtime_done
:no_runtime
echo  [!] No OpenXR runtime is set. For the MeganeX: SteamVR - Settings -
echo      OpenXR - "Set SteamVR as OpenXR Runtime". For a Rift S: the Oculus
echo      app - Settings - General - OpenXR Runtime.
:runtime_done
echo.
set /p "OK=  Continue? [Y/N] "
if /i not "%OK%"=="Y" goto cancelled

rem --- 3. Download and verify the build -------------------------------------
echo.
echo  Downloading the latest Leonida VR build ...
if exist "%WORK%" rmdir /s /q "%WORK%"
mkdir "%WORK%" || goto failed
curl.exe -fL --retry 3 -o "%WORK%\leonida-vr-win64.zip" "%BASEURL%/leonida-vr-win64.zip" || goto download_failed
curl.exe -fL --retry 3 -o "%WORK%\SHA256SUMS.txt" "%BASEURL%/SHA256SUMS.txt" || goto download_failed

set "WANT="
for /f "usebackq tokens=1" %%h in ("%WORK%\SHA256SUMS.txt") do if not defined WANT set "WANT=%%h"
set "GOT="
for /f "skip=1 tokens=* delims=" %%h in ('certutil -hashfile "%WORK%\leonida-vr-win64.zip" SHA256') do if not defined GOT set "GOT=%%h"
set "GOT=%GOT: =%"
if /i not "%GOT%"=="%WANT%" goto hash_failed
echo  Download verified (SHA-256 %WANT%).

mkdir "%WORK%\x" || goto failed
tar -xf "%WORK%\leonida-vr-win64.zip" -C "%WORK%\x" || goto failed
if not exist "%WORK%\x\vodka.exe" goto failed

rem --- 4. Make or update the VR copy ----------------------------------------
if exist "%DEST%\vodka.exe" (
  echo  The VR copy already exists: updating its VR build only.
) else (
  echo  Copying your VODKA folder to the VR copy. This can take a while ...
  robocopy "%SRC%" "%DEST%" /E /NFL /NDL /NJH /NJS /NP >nul
  if errorlevel 8 goto failed
)
copy /y "%WORK%\x\vodka.exe" "%DEST%\vodka.exe" >nul || goto failed
copy /y "%WORK%\x\openxr_loader.dll" "%DEST%\openxr_loader.dll" >nul || goto failed
copy /y "%WORK%\x\BUILD.txt" "%DEST%\LEONIDA-VR-BUILD.txt" >nul
copy /y "%WORK%\x\vr.example.txt" "%DEST%\vr.example.txt" >nul
robocopy "%WORK%\x\shader-replace" "%DEST%\shader-replace" /E /NFL /NDL /NJH /NJS /NP >nul
if errorlevel 8 goto failed
if not exist "%DEST%\vr.txt" copy /y "%WORK%\x\vr.example.txt" "%DEST%\vr.txt" >nul

rem --- 5. A starter that points the build at vr.txt -------------------------
> "%DEST%\Start-Leonida-VR.bat" (
  echo @echo off
  echo rem Starts the VODKA launcher of this VR copy with the headset settings file.
  echo set "LARP_VR_FILE=%%~dp0vr.txt"
  echo start "" "%%~dp0vodka-launcher.exe"
)

rmdir /s /q "%WORK%" 2>nul
echo.
echo  Done. The VR copy is ready:  %DEST%
echo.
echo  Before playing:
echo   1. Start SteamVR with the headset tracking (or, for a Rift S, the
echo      Oculus app). Keep the desktop game window focused for keyboard/mouse.
echo   2. Start the game with  Start-Leonida-VR.bat  in the VR copy
echo      (not the normal launcher shortcut).
echo   3. In the launcher: frame generation OFF, Frame Warp OFF,
echo      resolution 1920x1080, HDR off. With frame generation on, the
echo      headset gets nothing.
echo   4. Do NOT press "Check updates" in the VR copy: it would replace the VR build.
echo   5. Enter offline free roam and put on the headset.
echo.
echo  Settings while playing: edit vr.txt in the VR copy (it reloads live).
echo  To recentre: face forward and raise the "recenter" number in vr.txt.
echo  Colours in vr.txt were tuned on a Rift S LCD: on an OLED headset try
echo  contrast = 1, saturation = 1, gamma = 1 first, then adjust live.
echo  To update to a newer test build later: run this setup again.
echo.
pause
exit /b 0

:bad_src
echo.
echo  [x] "%SRC%" does not look like a VODKA folder (needs vodka.exe,
echo      vodka-launcher.exe and the shader-replace folder).
goto end_fail
:download_failed
echo.
echo  [x] The download failed. Check your internet connection, or see
echo      https://github.com/%REPO%/releases
goto end_fail
:hash_failed
echo.
echo  [x] The download does not match its checksum. Nothing was installed.
echo      expected %WANT%
echo      got      %GOT%
goto end_fail
:cancelled
echo  Cancelled. Nothing was changed.
pause
exit /b 1
:failed
echo.
echo  [x] Setup failed at the step above. Nothing in your original VODKA
echo      folder was changed.
:end_fail
echo.
pause
exit /b 1
