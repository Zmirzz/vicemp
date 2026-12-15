@echo off
if not exist "%~dp0target\standalone\ViceMP.exe" (
  echo Build the launcher first with scripts\build-launcher.ps1
  exit /b 1
)
start "" "%~dp0target\standalone\ViceMP.exe"
