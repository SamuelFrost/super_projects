@echo off
setlocal EnableExtensions
rem cmd.exe cannot use a \\wsl.localhost working directory, so run initializeCommand.sh in WSL.
for %%I in ("%~dp0..\..\..") do set "ROOT=%%~fI"
set "WSL_DISTRO="
for /f "tokens=1,2 delims=\" %%A in ("%ROOT%") do (
	if /i "%%A"=="wsl.localhost" set "WSL_DISTRO=%%B"
	if /i "%%A"=="wsl$" set "WSL_DISTRO=%%B"
)
if defined WSL_DISTRO (
	wsl.exe -d "%WSL_DISTRO%" -e sh -c "set -ef; IFS=; root=$(wslpath -u $1); case $root in /*) ;; *) exit 1;; esac; cd -- $root; unset IFS; exec sh .devcontainer/scripts/shell/initializeCommand.sh" sh "%ROOT%"
) else (
	wsl.exe -e sh -c "set -ef; IFS=; root=$(wslpath -u $1); case $root in /*) ;; *) exit 1;; esac; cd -- $root; unset IFS; exec sh .devcontainer/scripts/shell/initializeCommand.sh" sh "%ROOT%"
)
exit /b %ERRORLEVEL%
