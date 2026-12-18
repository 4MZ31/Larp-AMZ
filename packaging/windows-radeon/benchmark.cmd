@echo off
setlocal
title Larp - Benchmark automatique du prologue
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\launch.ps1" -Benchmark %*
set "rc=%errorlevel%"
if "%~1"=="" pause
exit /b %rc%
