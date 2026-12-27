use base64::Engine;
use std::{
    io,
    os::windows::process::CommandExt,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::System::Services::*;
static STOP: AtomicBool = AtomicBool::new(false);
pub fn stopping() -> bool {
    STOP.load(Ordering::Acquire)
}
unsafe extern "system" fn control(code: u32) {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        STOP.store(true, Ordering::Release);
    }
}
fn name() -> Vec<u16> {
    "BellScheduler\0".encode_utf16().collect()
}
unsafe extern "system" fn entry(_: u32, _: *mut *mut u16) {
    let h = RegisterServiceCtrlHandlerW(name().as_ptr(), Some(control));
    if h.is_null() {
        return;
    }
    let report = |state, error| {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING {
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
            } else {
                0
            },
            dwWin32ExitCode: error,
            ..Default::default()
        };
        SetServiceStatus(h, &status);
    };
    report(SERVICE_RUNNING, 0);
    let result = crate::service::run(&crate::service::schedule_path());
    report(SERVICE_STOPPED, if result.is_ok() { 0 } else { 1066 });
}
pub fn dispatch() {
    let mut n = name();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: n.as_mut_ptr(),
            lpServiceProc: Some(entry),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    unsafe {
        if StartServiceCtrlDispatcherW(table.as_ptr()) == 0 {
            std::process::exit(1)
        }
    }
}
pub fn configure(start: bool) -> io::Result<bool> {
    let exe = std::env::current_exe()?;
    let mut voices = exe.parent().unwrap().join("assets/voices");
    if !voices.exists() {
        voices = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/voices");
    }
    let quote = |p: &std::path::Path| base64::engine::general_purpose::STANDARD.encode(p.to_string_lossy().as_bytes());
    let script = format!(
        "$ErrorActionPreference='Stop'\nfunction DecodePath([string]$value){{ [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($value)) }}\n$enable={}\n$app=DecodePath '{}'\n$runtime=DecodePath '{}'\n$voices=DecodePath '{}'\n{}",
        if start { "$true" } else { "$false" },
        quote(&exe),
        quote(&crate::runtime()),
        quote(&voices),
        include_str!("service.ps1")
    );
    elevate(script)
}
fn elevate(script: String) -> io::Result<bool> {
    let data = base64::engine::general_purpose::STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let result=std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe").creation_flags(0x08000000).args(["-NoProfile","-Command",&format!("$ErrorActionPreference='Stop'; $p=Start-Process -FilePath (Join-Path $PSHOME powershell.exe) -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList '-NoProfile -EncodedCommand {data}'; exit $p.ExitCode")]).status()?;
    match result.code(){Some(0)=>Ok(true),Some(42)=>Ok(false),_=>Err(io::Error::other("Windows could not change the service. Check administrator approval and installation permissions."))}
}

pub fn firewall(port: u16) -> io::Result<()> {
    elevate(format!(r#"$ErrorActionPreference='Stop'
$name='BellSchedulerWeb-{port}'
if (!(Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue)) {{
 New-NetFirewallRule -Name $name -DisplayName "Bell Scheduler web {port}" -Direction Inbound -Protocol TCP -LocalPort {port} -RemoteAddress LocalSubnet -Profile Private -Action Allow
}}
exit 0"#)).map(|_|())
}
pub fn tray() -> io::Result<()> {
    let script = include_str!("tray.ps1").replace("OWNER_ID", &std::process::id().to_string());
    std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-STA", "-Command", &script])
        .spawn()
        .map(|_| ())
}
