@echo off
rem Wrapper for new-portable.ps1 (see there). Example: scripts\new-portable.cmd -To portable2
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0new-portable.ps1" %*
exit /b %ERRORLEVEL%
