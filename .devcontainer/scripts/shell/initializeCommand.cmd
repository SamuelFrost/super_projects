@echo off
setlocal EnableExtensions
rem The Windows devcontainer CLI starts cmd.exe in \\wsl.localhost\... .
rem cmd.exe leaves that directory, so convert it and run the shell script in WSL.
for %%I in ("%~dp0..\..\..") do set "ROOT=%%~fI"
wsl.exe -e sh -c "root=$(wslpath -u '%ROOT%'); cd $root && exec sh .devcontainer/scripts/shell/initializeCommand.sh"
exit /b %ERRORLEVEL%
