$svc=Get-Service BellScheduler -ErrorAction SilentlyContinue
if (!$enable) {
 if (!$svc) {exit 42}
 Set-Service BellScheduler -StartupType Disabled
 Stop-Service BellScheduler
 exit 0
}
$dir=Join-Path $env:ProgramFiles 'Bell Scheduler Service'
$root=Join-Path $env:ProgramData 'Bell Scheduler'
New-Item -ItemType Directory -Force -Path $dir,"$dir\assets",$root | Out-Null
if ((Get-Item $root).Attributes -band [IO.FileAttributes]::ReparsePoint) {exit 2}
& "$env:SystemRoot\System32\icacls.exe" $root /grant '*S-1-5-19:(OI)(CI)M'
if ($LASTEXITCODE) {exit 3}
Copy-Item -LiteralPath $app -Destination "$dir\scheduler.exe" -Force
Copy-Item -LiteralPath $runtime -Destination $dir -Recurse -Force
if (Test-Path $voices) {Copy-Item -LiteralPath $voices -Destination "$dir\assets" -Recurse -Force}
if (!$svc) {
 $line='create BellScheduler binPath= "\"'+$dir+'\scheduler.exe\" --windows-service" start= auto obj= "NT AUTHORITY\LocalService"'
 $p=Start-Process "$env:SystemRoot\System32\sc.exe" -ArgumentList $line -Wait -PassThru -WindowStyle Hidden
 if ($p.ExitCode) {exit 4}
}
Set-Service BellScheduler -StartupType Automatic
Start-Service BellScheduler
exit 0
