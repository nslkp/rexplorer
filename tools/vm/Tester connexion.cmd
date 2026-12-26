@echo off
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0test-service.ps1" -Connexion
pause
