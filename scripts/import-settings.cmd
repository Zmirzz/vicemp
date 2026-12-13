@echo off
rem Wrapper for import-settings.ps1 (see there). Example: scripts\import-settings.cmd -DryRun
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0import-settings.ps1" %*
exit /b %ERRORLEVEL%
