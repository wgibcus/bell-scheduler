# Bell Scheduler for Windows 0.1.8

Open Bell-Scheduler-0.1.8.msi to install. After downloading from GitHub, double-click Restore.cmd first. It rebuilds the installer and full source archive from the numbered parts and checks both against MD5SUMS.txt. MD5 checks for accidental damage only.

Extract the source archive for the complete Rust project, voice models, runtime, assets and installer builder. The editable code is also included under code. Build from the extracted project using Python and Rust on Windows. Update the version in Cargo.toml and run python package_windows.py to create the next installer, source archive and MD5SUMS.txt.
