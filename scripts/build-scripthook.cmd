@echo off
rem Wrapper for build-scripthook.ps1 (see there). Example: scripts\build-scripthook.cmd -SkipTests
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-scripthook.ps1" %*
exit /b %ERRORLEVEL%
