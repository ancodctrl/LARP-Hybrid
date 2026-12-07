@echo off
setlocal
set "LARP_DRIVER_CACHE_LIMIT=0"
set "LARP_DRIVER_CACHE_PRESSURE_MB="
set "LARP_TEXHEAP_FIT=1"
call "%~dp0series-s.cmd" %*
exit /b %errorlevel%
