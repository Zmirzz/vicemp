@echo off
rem Runs Vodka for ViceMP testing from ViceMP's own portable folder, so test runs never read or
rem write anyone's existing Vodka setup: saves, settings, cache, mods folder, launcher settings.
rem
rem   scripts\vodka-test.cmd [the arguments you normally give vodka.exe, passed through unchanged]
rem
rem Everything Vodka writes goes under <ViceMP>\portable\ (VICEMP_PORTABLE overrides it):
rem   data\   saves and Vodka settings of the test profile (LARP_DATA_DIR)
rem   cache\  shader and image cache (LARP_CACHE_DIR); the first run rebuilds it, which is slow
rem   mods\   vicemp.dll and vicemp.log (LARP_MODS_DIR)
rem These three are always set here, even if your environment sets them for normal play.
rem
rem Only to find vodka.exe and the game, the Vodka launcher's settings are READ (never written):
rem %APPDATA%\app.skuza.vodka\launcher-config.json, larpExe and gameDir, unless VODKA_EXE or
rem LARP_GAME_DIR are set. Its dataDir and cacheDir are never used.
rem
rem Vodka keeps saves in <data folder>\<title id>\saves and takes the data folder from
rem LARP_DATA_DIR when it is set (Vodka crates/larp-core/src/config.rs). The test profile starts
rem with no saves and default Vodka settings.
setlocal

set "LAUNCHER_CFG=%APPDATA%\app.skuza.vodka\launcher-config.json"
if exist "%LAUNCHER_CFG%" (
  for /f "usebackq tokens=1,* delims==" %%A in (`powershell -NoProfile -Command "$p=(Get-Content -Raw -LiteralPath $env:LAUNCHER_CFG | ConvertFrom-Json).paths; 'CFG_EXE='+$p.larpExe; 'CFG_GAME='+$p.gameDir"`) do set "%%A=%%B"
)
if not defined VODKA_EXE if defined CFG_EXE set "VODKA_EXE=%CFG_EXE%"
if not defined LARP_GAME_DIR if defined CFG_GAME set "LARP_GAME_DIR=%CFG_GAME%"

if not defined VODKA_EXE (
  echo usage: set VODKA_EXE=C:\path\to\vodka.exe
  echo        %~nx0 [vodka arguments]
  exit /b 2
)
for %%F in ("%VODKA_EXE%") do (
  set "VODKA=%%~fF"
  set "VODKA_DIR=%%~dpF"
)
if not exist "%VODKA%" (
  echo vodka.exe not found: %VODKA%
  exit /b 2
)
rem vodka.exe needs the game folder; the Vodka launcher normally passes it (its gameDir).
if not defined LARP_GAME_DIR (
  echo set LARP_GAME_DIR to your game folder first ^(the Vodka launcher's "gameDir" setting^).
  exit /b 2
)
if not defined VICEMP_PORTABLE set "VICEMP_PORTABLE=%~dp0..\portable"
for %%F in ("%VICEMP_PORTABLE%") do set "VICEMP_PORTABLE=%%~fF"
rem Never inside the Vodka launcher's own folder (the player's saves, settings and cache).
call set "VICEMP_REST=%%VICEMP_PORTABLE:%APPDATA%\app.skuza.vodka=%%"
if /i not "%VICEMP_REST%"=="%VICEMP_PORTABLE%" (
  echo Refusing: %VICEMP_PORTABLE% is inside the Vodka launcher's folder.
  exit /b 1
)

rem vicemp.dll in Vodka's own mods folder would also load in normal play.
if exist "%VODKA_DIR%mods\vicemp.dll" (
  echo Found vicemp.dll in "%VODKA_DIR%mods". Remove it: ViceMP loads it from its portable mods folder only.
  exit /b 1
)

set "DLL=%~dp0..\target\release\vicemp.dll"
if not exist "%DLL%" (
  echo %DLL% not found. Build it first: cargo build --release -p vicemp-client
  exit /b 1
)

set "LARP_DATA_DIR=%VICEMP_PORTABLE%\data"
set "LARP_CACHE_DIR=%VICEMP_PORTABLE%\cache"
set "LARP_MODS_DIR=%VICEMP_PORTABLE%\mods"
for %%D in ("%LARP_DATA_DIR%" "%LARP_CACHE_DIR%" "%LARP_MODS_DIR%") do if not exist "%%~D" mkdir "%%~D" || exit /b 1
rem The plugin starts multiplayer only in a data folder carrying this marker.
if not exist "%LARP_DATA_DIR%\vicemp-test-data.txt" (
  > "%LARP_DATA_DIR%\vicemp-test-data.txt" echo ViceMP test data folder. Saves here are test saves, not your own.
)
copy /y "%DLL%" "%LARP_MODS_DIR%\vicemp.dll" >nul || exit /b 1

echo Portable data:  %LARP_DATA_DIR%
echo Portable cache: %LARP_CACHE_DIR%
echo Portable mods:  %LARP_MODS_DIR%
echo Game folder:    %LARP_GAME_DIR%
echo Paths Vodka will use:
"%VODKA%" config

echo.
echo Starting Vodka. The plugin log is %LARP_MODS_DIR%\vicemp.log
"%VODKA%" %*
exit /b %ERRORLEVEL%
