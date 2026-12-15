@echo off
rem Wrapper for build-vise.ps1 (see there). Example: scripts\build-vise.cmd -SkipTests
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-vise.ps1" %*
exit /b %ERRORLEVEL%
