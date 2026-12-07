@echo off
setlocal
set "LARP_MEMORY_SAVER=1"
call "%~dp0series-s.cmd" %*
exit /b %errorlevel%
