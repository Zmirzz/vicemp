@echo off
rem Runs Vodka for ViceMP testing with its own data folder, so test runs never read or write
rem your normal game saves or Vodka settings.
rem
rem   scripts\vodka-test.cmd [the arguments you normally give vodka.exe, passed through unchanged]
rem
rem vodka.exe, the game folder and the cache folder come from the Vodka launcher's settings
rem (%APPDATA%\app.skuza.vodka\launcher-config.json: larpExe, gameDir, cacheDir) unless
rem VODKA_EXE, LARP_GAME_DIR or LARP_CACHE_DIR are already set. The launcher's dataDir, which
rem holds your saves, is never used. The cache holds only derived data (shaders, the mapped
rem image), so sharing it just avoids rebuilding it.
rem
rem Vodka keeps saves in <data folder>\<title id>\saves and takes the data folder from
rem LARP_DATA_DIR when it is set (Vodka crates/larp-core/src/config.rs). This script sets it to
rem %LOCALAPPDATA%\vicemp\test-data, loads vicemp.dll from %LOCALAPPDATA%\vicemp\test-mods
rem (LARP_MODS_DIR) instead of Vodka's own mods folder, and changes nothing else.
rem The test profile starts with no saves and default Vodka settings.
setlocal

set "LAUNCHER_CFG=%APPDATA%\app.skuza.vodka\launcher-config.json"
if exist "%LAUNCHER_CFG%" (
  for /f "usebackq tokens=1,* delims==" %%A in (`powershell -NoProfile -Command "$p=(Get-Content -Raw -LiteralPath $env:LAUNCHER_CFG | ConvertFrom-Json).paths; 'CFG_EXE='+$p.larpExe; 'CFG_GAME='+$p.gameDir; 'CFG_CACHE='+$p.cacheDir"`) do set "%%A=%%B"
)
if not defined VODKA_EXE if defined CFG_EXE set "VODKA_EXE=%CFG_EXE%"
if not defined LARP_GAME_DIR if defined CFG_GAME set "LARP_GAME_DIR=%CFG_GAME%"
if not defined LARP_CACHE_DIR if defined CFG_CACHE set "LARP_CACHE_DIR=%CFG_CACHE%"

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
if "%LOCALAPPDATA%"=="" (
  echo LOCALAPPDATA is not set; refusing to guess a test folder.
  exit /b 2
)

rem vicemp.dll in Vodka's own mods folder would also load in normal play.
if exist "%VODKA_DIR%mods\vicemp.dll" (
  echo Found vicemp.dll in "%VODKA_DIR%mods". Remove it: ViceMP tests load it from the test folder only.
  exit /b 1
)

set "DLL=%~dp0..\target\release\vicemp.dll"
if not exist "%DLL%" (
  echo %DLL% not found. Build it first: cargo build --release -p vicemp-client
  exit /b 1
)

set "LARP_DATA_DIR=%LOCALAPPDATA%\vicemp\test-data"
set "LARP_MODS_DIR=%LOCALAPPDATA%\vicemp\test-mods"
if not exist "%LARP_DATA_DIR%" mkdir "%LARP_DATA_DIR%" || exit /b 1
if not exist "%LARP_MODS_DIR%" mkdir "%LARP_MODS_DIR%" || exit /b 1
rem The plugin starts multiplayer only in a data folder carrying this marker.
if not exist "%LARP_DATA_DIR%\vicemp-test-data.txt" (
  > "%LARP_DATA_DIR%\vicemp-test-data.txt" echo ViceMP test data folder. Saves here are test saves, not your own.
)
copy /y "%DLL%" "%LARP_MODS_DIR%\vicemp.dll" >nul || exit /b 1

echo Test data folder: %LARP_DATA_DIR%
echo Test mods folder: %LARP_MODS_DIR%
echo Game folder:      %LARP_GAME_DIR%
if defined LARP_CACHE_DIR echo Cache folder:     %LARP_CACHE_DIR%
echo Paths Vodka will use:
"%VODKA%" config

echo.
echo Starting Vodka. The plugin log is %LARP_MODS_DIR%\vicemp.log
"%VODKA%" %*
exit /b %ERRORLEVEL%
