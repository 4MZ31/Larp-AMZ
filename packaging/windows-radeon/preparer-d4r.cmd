@echo off
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\prepare-d4r.ps1"
set "result=%ERRORLEVEL%"
pause
exit /b %result%
