"""Makes a release of the version in Cargo.toml:

    dist/<version>/Bell-Scheduler-<version>.msi          silent installer
    dist/<version>/Bell-Scheduler-<version>-source.zip   source and assets

Run it from anywhere:  python package_windows.py
A finished version is never overwritten; raise the version in Cargo.toml first,
or pass --again to remake the same one. Needs only Python, Rust and Windows.
"""
import hashlib
import ctypes
import os
import shutil
import subprocess
import sys
import tomllib
import uuid
from concurrent.futures import ThreadPoolExecutor
from ctypes import wintypes
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile

APP = Path(__file__).resolve().parent
NAME = "Bell Scheduler"
MAKER = "Wayne Gibcus"
# Windows recognises earlier versions by this code. Never change it.
UPGRADE_CODE = "{6F0B7B0E-52C5-4E0B-9C53-0D7C3B0C6A16}"
SOURCE = ("src", "assets", "vendor", "runtime", "installer", "build.rs", "Cargo.toml", "Cargo.lock",
          "package_windows.py", "CLAUDE.md", "MECHANICS.md", "mechanics.json", "QSYS.md", "Windows.txt")
# Microsoft C++ runtime: the app needs the first, the voices need all four.
CPP = ("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll")


def files_in(folder):
    return sorted(f for f in folder.rglob("*")
                  if f.is_file() and "__pycache__" not in f.parts and f.suffix != ".pyc")


def program_files(exe):
    """Everything that gets installed: {path inside the program folder: file}."""
    files = {f"{NAME}.exe": exe, "Read me.txt": APP / "Windows.txt", "QSYS.md": APP / "QSYS.md"}
    for f in files_in(APP / "runtime"):
        files[f.relative_to(APP).as_posix()] = f
    for f in files_in(APP / "assets/voices"):
        # The bin and lib folders hold the Linux voice engine.
        if f.suffix != ".sh" and not {"bin", "lib"} & set(f.relative_to(APP).parts):
            files[f.relative_to(APP).as_posix()] = f
    system = Path(os.environ["SystemRoot"], "System32")
    for name in CPP:
        files[f"runtime/{name}"] = system / name
    files[CPP[0]] = system / CPP[0]
    return files


def make_source_zip(target, version):
    with ZipFile(target, "w", ZIP_DEFLATED, compresslevel=1) as z:
        for item in SOURCE:
            path = APP / item
            for f in files_in(path) if path.is_dir() else [path]:
                # Voice models barely shrink: storing them as they are saves minutes.
                dense = f.stat().st_size > 20_000_000
                z.write(f, f"{NAME} {version} source/{f.relative_to(APP).as_posix()}",
                        ZIP_STORED if dense else ZIP_DEFLATED)
        return len(z.namelist())


# --- cabinets ---------------------------------------------------------------

def split(files):
    """Groups files into cabinets of similar size, so they can be packed side by side."""
    big = [[item] for item in files if item[1].stat().st_size > 60_000_000]
    rest = [item for item in files if item[1].stat().st_size <= 60_000_000]
    groups, size = [[]], 0
    for item in rest:
        if groups[-1] and size + item[1].stat().st_size > 45_000_000:
            groups.append([])
            size = 0
        groups[-1].append(item)
        size += item[1].stat().st_size
    return big + groups


def make_cabinet(number, group, ids, work):
    name = f"app{number}.cab"
    # Voice models barely shrink, so they get the quick method.
    kind = "MSZIP" if group[0][1].stat().st_size > 60_000_000 else "LZX"
    lines = [".OPTION EXPLICIT", f".Set CabinetNameTemplate={name}", f'.Set DiskDirectory1="{work}"',
             ".Set Cabinet=on", ".Set Compress=on", f".Set CompressionType={kind}",
             ".Set CompressionMemory=21", ".Set MaxDiskSize=0", ".Set CabinetFileCountThreshold=0",
             ".Set FolderFileCountThreshold=0", ".Set FolderSizeThreshold=0",
             ".Set RptFileName=nul", ".Set InfFileName=nul"]
    lines += [f'"{path}" {ids[inside]}' for inside, path in group]
    ddf = work / f"app{number}.ddf"
    ddf.write_text("\n".join(lines) + "\n", encoding="mbcs")
    done = subprocess.run(["makecab.exe", "/V0", "/F", str(ddf)], capture_output=True, text=True, cwd=work)
    if done.returncode or not (work / name).is_file():
        raise SystemExit(f"Packing {name} failed:\n{done.stdout}{done.stderr}")
    return work / name


# --- Windows Installer database ----------------------------------------------

msi = ctypes.WinDLL("msi")
H = wintypes.ULONG
msi.MsiOpenDatabaseW.argtypes = [wintypes.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(H)]
msi.MsiDatabaseOpenViewW.argtypes = [H, wintypes.LPCWSTR, ctypes.POINTER(H)]
msi.MsiViewExecute.argtypes = [H, H]
msi.MsiCreateRecord.argtypes = [wintypes.UINT]
msi.MsiCreateRecord.restype = H
msi.MsiRecordSetStringW.argtypes = [H, wintypes.UINT, wintypes.LPCWSTR]
msi.MsiRecordSetInteger.argtypes = [H, wintypes.UINT, ctypes.c_int]
msi.MsiRecordSetStreamW.argtypes = [H, wintypes.UINT, wintypes.LPCWSTR]
msi.MsiGetSummaryInformationW.argtypes = [H, wintypes.LPCWSTR, wintypes.UINT, ctypes.POINTER(H)]
msi.MsiSummaryInfoSetPropertyW.argtypes = [H, wintypes.UINT, wintypes.UINT, ctypes.c_int, ctypes.c_void_p, wintypes.LPCWSTR]
for call in ("MsiSummaryInfoPersist", "MsiDatabaseCommit", "MsiCloseHandle", "MsiViewClose"):
    getattr(msi, call).argtypes = [H]


def check(code, what):
    if code:
        raise SystemExit(f"Windows Installer error {code}: {what}")


class Database:
    def __init__(self, path):
        self.handle = H()
        check(msi.MsiOpenDatabaseW(str(path), ctypes.c_void_p(3), ctypes.byref(self.handle)), path)

    def run(self, sql, rows=((),)):
        view = H()
        check(msi.MsiDatabaseOpenViewW(self.handle, sql, ctypes.byref(view)), sql)
        for row in rows:
            record = msi.MsiCreateRecord(len(row)) if row else 0
            for i, value in enumerate(row, 1):
                if isinstance(value, Path):
                    check(msi.MsiRecordSetStreamW(record, i, str(value)), value)
                elif isinstance(value, int):
                    msi.MsiRecordSetInteger(record, i, value)
                elif value is not None:
                    msi.MsiRecordSetStringW(record, i, value)
            check(msi.MsiViewExecute(view, record), f"{sql} {row}")
            msi.MsiViewClose(view)
            if record:
                msi.MsiCloseHandle(record)
        msi.MsiCloseHandle(view)

    def table(self, name, columns, keys, rows):
        """columns: 'Name TYPE, ...' in Windows Installer SQL."""
        parts = [c.strip().split(" ", 1) for c in columns.split(",")]
        self.run(f"CREATE TABLE `{name}` (" + ", ".join(f"`{c}` {t}" for c, t in parts)
                 + " PRIMARY KEY " + ", ".join(f"`{k}`" for k in keys.split()) + ")")
        self.insert(name, [c for c, _ in parts], rows)

    def insert(self, name, columns, rows):
        self.run(f"INSERT INTO `{name}` (" + ", ".join(f"`{c}`" for c in columns)
                 + ") VALUES (" + ", ".join("?" * len(columns)) + ")", rows)

    def summary(self, values):
        info = H()
        check(msi.MsiGetSummaryInformationW(self.handle, None, 20, ctypes.byref(info)), "summary")
        for key, value in values.items():
            number = isinstance(value, int)
            kind = 30 if not number else 2 if key == 1 else 3
            check(msi.MsiSummaryInfoSetPropertyW(info, key, kind, value if number else 0, None,
                                                 None if number else value), f"summary {key}")
        check(msi.MsiSummaryInfoPersist(info), "summary")
        msi.MsiCloseHandle(info)

    def save(self):
        check(msi.MsiDatabaseCommit(self.handle), "saving")
        msi.MsiCloseHandle(self.handle)


def guid(text=None):
    value = uuid.uuid5(uuid.UUID(UPGRADE_CODE), text) if text else uuid.uuid4()
    return "{" + str(value).upper() + "}"


def make_msi(target, version, files, helper, work):
    groups = split(list(files.items()))
    order = [item for group in groups for item in group]
    ids = {inside: f"F{n:05}" for n, (inside, _) in enumerate(order, 1)}
    with ThreadPoolExecutor(max(2, (os.cpu_count() or 4) - 2)) as pool:
        cabinets = list(pool.map(lambda g: make_cabinet(g[0], g[1], ids, work), enumerate(groups, 1)))

    folders = {".": "INSTALLFOLDER"}
    folder_rows = [("TARGETDIR", None, "SourceDir"), ("LocalAppDataFolder", "TARGETDIR", "."),
                   ("ProgramsFolder", "LocalAppDataFolder", "Programs"),
                   ("INSTALLFOLDER", "ProgramsFolder", f"BELLSCHD|{NAME}"),
                   ("DesktopFolder", "TARGETDIR", "."), ("ProgramMenuFolder", "TARGETDIR", ".")]

    def folder(path):
        key = path.as_posix()
        if key not in folders:
            parent = folder(path.parent)
            folders[key] = f"D{len(folders):04}"
            folder_rows.append((folders[key], parent, f"{folders[key]}|{path.name}"))
        return folders[key]

    components, file_rows = [], []
    for n, (inside, path) in enumerate(order, 1):
        inner, key = Path(inside), ids[inside]
        short = f"{key}{''.join(c for c in inner.suffix if c.isalnum() or c == '.')[:4]}"
        components.append((f"C{key}", guid(inside.lower()), folder(inner.parent), 256, None, key))
        file_rows.append((key, f"C{key}", f"{short}|{inner.name}", path.stat().st_size, None, None, 512, n))
    media, last = [], 0
    for n, group in enumerate(groups, 1):
        last += len(group)
        media.append((n, last, None, f"#app{n}.cab", None, None))

    main = ids[f"{NAME}.exe"]
    about = "School bells, music and announcements"
    fresh = 'NOT (REMOVE="ALL") AND NOT UPGRADINGPRODUCTCODE'
    db = Database(target)
    db.table("Property", "Property CHAR(72) NOT NULL, Value LONGCHAR NOT NULL LOCALIZABLE", "Property", [
        ("ProductCode", guid()), ("ProductName", NAME), ("ProductVersion", version), ("ProductLanguage", "1033"),
        ("Manufacturer", MAKER), ("UpgradeCode", UPGRADE_CODE), ("ARPPRODUCTICON", "App.ico"), ("ARPNOMODIFY", "1"),
        ("SecureCustomProperties", "NEWERFOUND;PREVIOUSFOUND"),
        # Always lay down this version's files; the previous version's are being removed.
        ("REINSTALLMODE", "amus"),
        # Never restart the PC or ask about open files: the helper closes the app itself.
        ("REBOOT", "ReallySuppress"), ("MSIRESTARTMANAGERCONTROL", "Disable")])
    db.table("Directory", "Directory CHAR(72) NOT NULL, Directory_Parent CHAR(72), DefaultDir CHAR(255) NOT NULL LOCALIZABLE",
             "Directory", folder_rows)
    db.table("Component", "Component CHAR(72) NOT NULL, ComponentId CHAR(38), Directory_ CHAR(72) NOT NULL, "
             "Attributes SHORT NOT NULL, Condition CHAR(255), KeyPath CHAR(72)", "Component", components)
    db.table("Feature", "Feature CHAR(38) NOT NULL, Feature_Parent CHAR(38), Title CHAR(64) LOCALIZABLE, "
             "Description CHAR(255) LOCALIZABLE, Display SHORT, Level SHORT NOT NULL, Directory_ CHAR(72), "
             "Attributes SHORT NOT NULL", "Feature", [("App", None, NAME, about, 1, 1, "INSTALLFOLDER", 0)])
    db.table("FeatureComponents", "Feature_ CHAR(38) NOT NULL, Component_ CHAR(72) NOT NULL", "Feature_ Component_",
             [("App", row[0]) for row in components])
    db.table("File", "File CHAR(72) NOT NULL, Component_ CHAR(72) NOT NULL, FileName CHAR(255) NOT NULL LOCALIZABLE, "
             "FileSize LONG NOT NULL, Version CHAR(72), Language CHAR(20), Attributes SHORT, Sequence LONG NOT NULL",
             "File", file_rows)
    db.table("Media", "DiskId SHORT NOT NULL, LastSequence LONG NOT NULL, DiskPrompt CHAR(64) LOCALIZABLE, "
             "Cabinet CHAR(255), VolumeLabel CHAR(32), Source CHAR(72)", "DiskId", media)
    db.table("Shortcut", "Shortcut CHAR(72) NOT NULL, Directory_ CHAR(72) NOT NULL, Name CHAR(128) NOT NULL LOCALIZABLE, "
             "Component_ CHAR(72) NOT NULL, Target CHAR(72) NOT NULL, Arguments CHAR(255), "
             "Description CHAR(255) LOCALIZABLE, Hotkey SHORT, Icon_ CHAR(72), IconIndex SHORT, ShowCmd SHORT, "
             "WkDir CHAR(72)", "Shortcut",
             [(key, where, f"BELLSCHD|{NAME}", f"C{main}", f"[#{main}]", None, about, None, None, None, 1, "INSTALLFOLDER")
              for key, where in (("DesktopShortcut", "DesktopFolder"), ("StartMenuShortcut", "ProgramMenuFolder"))])
    db.table("Icon", "Name CHAR(72) NOT NULL, Data OBJECT NOT NULL", "Name", [("App.ico", APP / "assets/app-icon.ico")])
    db.table("Binary", "Name CHAR(72) NOT NULL, Data OBJECT NOT NULL", "Name", [("Helper", helper)])
    # 66: run the carried helper, carry on whatever it returns. 194: the same without waiting.
    db.table("CustomAction", "Action CHAR(72) NOT NULL, Type SHORT NOT NULL, Source CHAR(72), Target CHAR(255)", "Action", [
        ("CloseApp", 66, "Helper", 'stop "[INSTALLFOLDER]."'), ("RemoveApp", 66, "Helper", 'remove "[INSTALLFOLDER]."')]
        + [(name, 194, "Helper", 'start "[INSTALLFOLDER]."') for name in ("ReopenApp", "ReopenAfterFailure", "ReopenAfterCancel")])
    # Attributes 768: every version up to and including this one is replaced. 2: a newer one is only noticed.
    db.table("Upgrade", "UpgradeCode CHAR(38) NOT NULL, VersionMin CHAR(20), VersionMax CHAR(20), Language CHAR(255), "
             "Attributes LONG NOT NULL, Remove CHAR(255), ActionProperty CHAR(72) NOT NULL",
             "UpgradeCode VersionMin VersionMax Language Attributes", [
                 (UPGRADE_CODE, "0.0.0", version, None, 768, None, "PREVIOUSFOUND"),
                 (UPGRADE_CODE, version, None, None, 2, None, "NEWERFOUND")])
    db.table("LaunchCondition", "Condition CHAR(255) NOT NULL, Description CHAR(255) NOT NULL LOCALIZABLE", "Condition",
             [("Installed OR NOT NEWERFOUND", f"A newer version of {NAME} is already installed.")])
    sequence = "Action CHAR(72) NOT NULL, Condition CHAR(255), Sequence SHORT"
    db.table("InstallExecuteSequence", sequence, "Action", [
        ("FindRelatedProducts", None, 25), ("LaunchConditions", None, 100), ("ValidateProductID", None, 700),
        ("CostInitialize", None, 800), ("FileCost", None, 900), ("CostFinalize", None, 1000),
        ("MigrateFeatureStates", None, 1200), ("CloseApp", fresh, 1300),
        ("RemoveApp", 'REMOVE="ALL" AND NOT UPGRADINGPRODUCTCODE', 1310), ("InstallValidate", None, 1400),
        ("InstallInitialize", None, 1500), ("RemoveExistingProducts", None, 1510), ("ProcessComponents", None, 1600),
        ("UnpublishFeatures", None, 1800), ("RemoveShortcuts", None, 3200), ("RemoveFiles", None, 3500),
        ("InstallFiles", None, 4000), ("CreateShortcuts", None, 4500), ("RegisterUser", None, 6000),
        ("RegisterProduct", None, 6100), ("PublishFeatures", None, 6300), ("PublishProduct", None, 6400),
        ("InstallFinalize", None, 6600), ("ReopenApp", fresh, 6700),
        ("ReopenAfterFailure", fresh, -3), ("ReopenAfterCancel", fresh, -2)])
    # No dialogs at all: opening the file shows at most a small progress bar.
    db.table("InstallUISequence", sequence, "Action", [
        ("FindRelatedProducts", None, 25), ("LaunchConditions", None, 100), ("CostInitialize", None, 800),
        ("FileCost", None, 900), ("CostFinalize", None, 1000), ("ExecuteAction", None, 1300)])
    db.table("AdminExecuteSequence", sequence, "Action", [
        ("CostInitialize", None, 800), ("FileCost", None, 900), ("CostFinalize", None, 1000),
        ("InstallValidate", None, 1400), ("InstallInitialize", None, 1500), ("InstallAdminPackage", None, 3900),
        ("InstallFiles", None, 4000), ("InstallFinalize", None, 6600)])
    db.table("AdminUISequence", sequence, "Action", [
        ("CostInitialize", None, 800), ("FileCost", None, 900), ("CostFinalize", None, 1000), ("ExecuteAction", None, 1300)])
    db.insert("_Streams", ["Name", "Data"], [(cab.name, cab) for cab in cabinets])
    # 15 = 10: compressed, and installs for the current user without administrator rights.
    db.summary({1: 1252, 2: "Installation Database", 3: f"{NAME} {version}", 4: MAKER, 5: "Installer",
                7: "x64;1033", 9: guid(), 14: 500, 15: 10, 18: "Bell Scheduler release script", 19: 2})
    db.save()
    return len(order)


def main():
    version = tomllib.loads((APP / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    final = APP / "dist" / version
    if final.exists() and "--again" not in sys.argv:
        raise SystemExit(f"Version {version} is already released. Raise the version in Cargo.toml first (or pass --again).")
    subprocess.run(["cargo", "build"], cwd=APP, check=True)
    work = APP / "target" / "release-work"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    helper = work / "helper.exe"
    subprocess.run(["rustc", "--edition=2021", "-O", "-Ctarget-feature=+crt-static", "-Cstrip=symbols",
                    str(APP / "installer/setup_helper.rs"), "-o", str(helper)], cwd=work, check=True)
    installer, source = work / f"Bell-Scheduler-{version}.msi", work / f"Bell-Scheduler-{version}-source.zip"
    with ThreadPoolExecutor(1) as pool:
        zipped = pool.submit(make_source_zip, source, version)
        installed = make_msi(installer, version, program_files(APP / "target/debug/bell-scheduler.exe"), helper, work)
        print(f"source: {zipped.result()} files, installer: {installed} files")
    # Only finished files reach dist.
    final.mkdir(parents=True, exist_ok=True)
    hashes = []
    for made in (installer, source):
        with made.open("rb") as stream:
            digest = hashlib.file_digest(stream, lambda: hashlib.md5(usedforsecurity=False)).hexdigest()
        hashes.append(f"{digest}  {made.name}\n")
        os.replace(made, final / made.name)
        print(final / made.name, (final / made.name).stat().st_size)
    (final / "MD5SUMS.txt").write_text("".join(hashes), encoding="ascii")
    shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
