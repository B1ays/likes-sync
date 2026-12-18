@echo off
rem Double-click or run from cmd: builds the portable version into .\dist
rem Arguments are passed on, e.g. build-portable.cmd -NoWeb
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-portable.ps1" %*
if errorlevel 1 (
  echo.
  echo Build failed.
  if "%~1"=="" pause
  exit /b 1
)
if "%~1"=="" pause
