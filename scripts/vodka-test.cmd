@echo off
rem Wrapper for vodka-test.ps1 (see there). Example: scripts\vodka-test.cmd -DryRun
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0vodka-test.ps1" %*
exit /b %ERRORLEVEL%
