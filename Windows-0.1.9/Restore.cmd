@echo off
cd /d "%~dp0"
copy /b /y parts\Bell-Scheduler-0.1.9.msi.000+parts\Bell-Scheduler-0.1.9.msi.001+parts\Bell-Scheduler-0.1.9.msi.002+parts\Bell-Scheduler-0.1.9.msi.003+parts\Bell-Scheduler-0.1.9.msi.004+parts\Bell-Scheduler-0.1.9.msi.005+parts\Bell-Scheduler-0.1.9.msi.006+parts\Bell-Scheduler-0.1.9.msi.007 "Bell-Scheduler-0.1.9.msi" >nul || goto fail
powershell.exe -NoProfile -Command "if ((Get-FileHash -Algorithm MD5 -LiteralPath 'Bell-Scheduler-0.1.9.msi').Hash -ne 'd64dbb650811f3ee0281d0333b38b70c') {exit 1}" || goto fail
copy /b /y parts\Bell-Scheduler-0.1.9-source.zip.000+parts\Bell-Scheduler-0.1.9-source.zip.001+parts\Bell-Scheduler-0.1.9-source.zip.002+parts\Bell-Scheduler-0.1.9-source.zip.003+parts\Bell-Scheduler-0.1.9-source.zip.004+parts\Bell-Scheduler-0.1.9-source.zip.005+parts\Bell-Scheduler-0.1.9-source.zip.006+parts\Bell-Scheduler-0.1.9-source.zip.007+parts\Bell-Scheduler-0.1.9-source.zip.008+parts\Bell-Scheduler-0.1.9-source.zip.009 "Bell-Scheduler-0.1.9-source.zip" >nul || goto fail
powershell.exe -NoProfile -Command "if ((Get-FileHash -Algorithm MD5 -LiteralPath 'Bell-Scheduler-0.1.9-source.zip').Hash -ne '643c46b119ff390de506d0961e56b44b') {exit 1}" || goto fail
echo Both files verified.
pause
exit /b 0
:fail
echo Restore failed. Check the numbered parts.
pause
exit /b 1