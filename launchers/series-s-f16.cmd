@echo off
setlocal
set "LARP_F16_NATIVE=1"
call "%~dp0series-s.cmd" %*
exit /b %errorlevel%
