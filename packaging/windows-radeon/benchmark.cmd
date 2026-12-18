@echo off
setlocal
title Larp - Automated prologue benchmark
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\launch.ps1" -Benchmark %*
set "rc=%errorlevel%"
if "%~1"=="" (
    echo Press any key to close this window.
    pause >nul
)
exit /b %rc%
