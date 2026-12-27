# Releasing a new version

The owner wants every new version, starting at 0.1.6, released the same way:

1. Raise `version` in `Cargo.toml` (0.1.6, 0.1.7, ...). Never reuse a released number.
2. Run `python package_windows.py`. It builds the app and makes `dist/<version>/` with:
   - `Bell-Scheduler-<version>-source.zip`: the source and assets.
   - `Bell-Scheduler-<version>.msi`: silently removes the previous version, installs the new one with
     everything it needs, and adds desktop and Start menu shortcuts.

Never change `UPGRADE_CODE` in `package_windows.py`: it is how an installer finds the previous version.
