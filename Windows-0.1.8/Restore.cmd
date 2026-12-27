@echo off
cd /d "%~dp0"
copy /b /y parts\Bell-Scheduler-0.1.8.msi.000+parts\Bell-Scheduler-0.1.8.msi.001+parts\Bell-Scheduler-0.1.8.msi.002+parts\Bell-Scheduler-0.1.8.msi.003+parts\Bell-Scheduler-0.1.8.msi.004+parts\Bell-Scheduler-0.1.8.msi.005+parts\Bell-Scheduler-0.1.8.msi.006+parts\Bell-Scheduler-0.1.8.msi.007 "Bell-Scheduler-0.1.8.msi" >nul || goto fail
powershell.exe -NoProfile -Command "if ((Get-FileHash -Algorithm MD5 -LiteralPath 'Bell-Scheduler-0.1.8.msi').Hash -ne '0632a69d8d45e7dfc5dd1523de9b33e2') {exit 1}" || goto fail
copy /b /y parts\Bell-Scheduler-0.1.8-source.zip.000+parts\Bell-Scheduler-0.1.8-source.zip.001+parts\Bell-Scheduler-0.1.8-source.zip.002+parts\Bell-Scheduler-0.1.8-source.zip.003+parts\Bell-Scheduler-0.1.8-source.zip.004+parts\Bell-Scheduler-0.1.8-source.zip.005+parts\Bell-Scheduler-0.1.8-source.zip.006+parts\Bell-Scheduler-0.1.8-source.zip.007+parts\Bell-Scheduler-0.1.8-source.zip.008+parts\Bell-Scheduler-0.1.8-source.zip.009 "Bell-Scheduler-0.1.8-source.zip" >nul || goto fail
powershell.exe -NoProfile -Command "if ((Get-FileHash -Algorithm MD5 -LiteralPath 'Bell-Scheduler-0.1.8-source.zip').Hash -ne '9fd0e8a2f6d814f20cfe0403e9b185b2') {exit 1}" || goto fail
echo Both files verified.
pause
exit /b 0
:fail
echo Restore failed. Check the numbered parts.
pause
exit /b 1