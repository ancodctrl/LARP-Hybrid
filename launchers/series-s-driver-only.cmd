@echo off
setlocal
set "LARP_DRIVER_CACHE_LIMIT=1"
set "LARP_DRIVER_CACHE_PRESSURE_MB="
set "LARP_TEXHEAP_FIT=0"
call "%~dp0series-s.cmd" %*
exit /b %errorlevel%
