@echo off
setlocal
set "LARP_DSTORAGE_HIT_DIRECT=0"
call "%~dp0series-s.cmd" %*
exit /b %errorlevel%
