use crate::windows_ui::wide;
use std::{
    ffi::c_void,
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

const NAME: &str = "BellScheduler";
const STOPPED: u32 = 1;
const START_PENDING: u32 = 2;
const STOP_PENDING: u32 = 3;
const RUNNING: u32 = 4;
const OWN_PROCESS: u32 = 0x10;
const DEMAND_START: u32 = 3;
const NORMAL_ERROR: u32 = 1;
const QUERY_STATUS: u32 = 0x04;
const START: u32 = 0x10;
const STOP: u32 = 0x20;
const SETUP_ACCESS: u32 = 0x02 | QUERY_STATUS | STOP; // CHANGE_CONFIG
const NOT_INSTALLED: i32 = 1060;

#[repr(C)]
struct ServiceEntry {
    name: *const u16,
    main: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
}

#[repr(C)]
#[derive(Default)]
struct ServiceStatus {
    service_type: u32,
    state: u32,
    controls: u32,
    win32_exit_code: u32,
    service_exit_code: u32,
    checkpoint: u32,
    wait_hint: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn StartServiceCtrlDispatcherW(table: *const ServiceEntry) -> i32;
    fn RegisterServiceCtrlHandlerExW(
        name: *const u16,
        handler: unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32,
        context: *mut c_void,
    ) -> isize;
    fn SetServiceStatus(handle: isize, status: &ServiceStatus) -> i32;
    fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> isize;
    fn OpenServiceW(manager: isize, name: *const u16, access: u32) -> isize;
    fn CloseServiceHandle(handle: isize) -> i32;
    fn QueryServiceStatus(handle: isize, status: &mut ServiceStatus) -> i32;
    fn ControlService(handle: isize, control: u32, status: &mut ServiceStatus) -> i32;
    fn StartServiceW(handle: isize, count: u32, args: *const *const u16) -> i32;
    fn CreateServiceW(
        manager: isize,
        name: *const u16,
        display: *const u16,
        access: u32,
        kind: u32,
        start: u32,
        error: u32,
        command: *const u16,
        group: *const u16,
        tag: *mut u32,
        dependencies: *const u16,
        account: *const u16,
        password: *const u16,
    ) -> isize;
    fn ChangeServiceConfigW(
        handle: isize,
        kind: u32,
        start: u32,
        error: u32,
        command: *const u16,
        group: *const u16,
        tag: *mut u32,
        dependencies: *const u16,
        account: *const u16,
        password: *const u16,
        display: *const u16,
    ) -> i32;
}

struct Service {
    handle: isize,
    stopping: bool,
}

static SERVICE: Mutex<Service> = Mutex::new(Service {
    handle: 0,
    stopping: false,
});

impl Service {
    fn report(&self, state: u32, exit_code: u32) -> io::Result<()> {
        let pending = matches!(state, START_PENDING | STOP_PENDING);
        let ok = unsafe {
            SetServiceStatus(
                self.handle,
                &ServiceStatus {
                    service_type: OWN_PROCESS,
                    state,
                    controls: if state == RUNNING { 0x05 } else { 0 }, // STOP | SHUTDOWN
                    win32_exit_code: exit_code,
                    service_exit_code: 0,
                    checkpoint: u32::from(pending),
                    wait_hint: if pending { 30_000 } else { 0 },
                },
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

pub fn dispatch() -> io::Result<()> {
    let name: Vec<_> = NAME.encode_utf16().chain([0]).collect();
    let table = [
        ServiceEntry {
            name: name.as_ptr(),
            main: Some(service_main),
        },
        ServiceEntry {
            name: ptr::null(),
            main: None,
        },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let name: Vec<_> = NAME.encode_utf16().chain([0]).collect();
    let start = {
        let mut service = SERVICE.lock().unwrap();
        service.handle =
            unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), control, ptr::null_mut()) };
        if service.handle == 0 {
            return;
        }
        service.report(START_PENDING, 0)
    };
    let result = start.and_then(|()| crate::windows_ui::run_service());
    let exit_code = match result {
        Ok(()) => 0,
        Err(error) => {
            if let Ok(path) = crate::storage::schedule_path(false) {
                record_error(&path, &error.to_string());
            }
            error.raw_os_error().unwrap_or(31) as u32 // ERROR_GEN_FAILURE
        }
    };
    let _ = SERVICE.lock().unwrap().report(STOPPED, exit_code);
}

unsafe extern "system" fn control(command: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match command {
        1 | 5 => {
            // STOP or SHUTDOWN
            let mut service = SERVICE.lock().unwrap();
            if !service.stopping {
                service.stopping = true;
                let _ = service.report(STOP_PENDING, 0);
            }
            0
        }
        4 => 0,   // INTERROGATE
        _ => 120, // ERROR_CALL_NOT_IMPLEMENTED
    }
}

pub fn running() -> io::Result<()> {
    SERVICE.lock().unwrap().report(RUNNING, 0)
}

pub fn stopping() -> bool {
    SERVICE.lock().unwrap().stopping
}

pub fn record_error(schedule: &Path, error: &str) {
    let _ = std::fs::write(schedule.with_file_name("service-error.txt"), error);
}

struct ServiceHandle(isize);

impl ServiceHandle {
    fn open(handle: isize) -> io::Result<Self> {
        if handle == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    fn status(&self) -> io::Result<ServiceStatus> {
        let mut status = ServiceStatus::default();
        check(unsafe { QueryServiceStatus(self.0, &mut status) })?;
        Ok(status)
    }

    fn wait_for(&self, state: u32) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let status = self.status()?;
            if status.state == state {
                return Ok(());
            }
            if status.state == STOPPED {
                return Err(io::Error::other(format!(
                    "The service stopped during startup (Windows status {}).",
                    status.win32_exit_code
                )));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other(
                    "Timed out waiting for the Bell Scheduler service.",
                ));
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    fn stop(&self) -> io::Result<()> {
        match self.status()?.state {
            STOPPED => return Ok(()),
            STOP_PENDING => return self.wait_for(STOPPED),
            START_PENDING => self.wait_for(RUNNING)?,
            _ => {}
        }
        let result = check(unsafe { ControlService(self.0, 1, &mut ServiceStatus::default()) });
        if let Err(error) = result {
            if error.raw_os_error() != Some(1062) { // ERROR_SERVICE_NOT_ACTIVE
                return Err(error);
            }
        }
        self.wait_for(STOPPED)
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn open_service(access: u32) -> io::Result<ServiceHandle> {
    let manager = ServiceHandle::open(unsafe { OpenSCManagerW(ptr::null(), ptr::null(), 1) })?;
    ServiceHandle::open(unsafe { OpenServiceW(manager.0, wide(NAME).as_ptr(), access) })
}

// None means the desktop-only installation has no service to control.
pub fn active() -> io::Result<Option<bool>> {
    match open_service(QUERY_STATUS) {
        Ok(service) => Ok(Some(service.status()?.state != STOPPED)),
        Err(error) if error.raw_os_error() == Some(NOT_INSTALLED) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn start() -> io::Result<()> {
    let service = open_service(QUERY_STATUS | START)?;
    match service.status()?.state {
        RUNNING => return Ok(()),
        START_PENDING => return service.wait_for(RUNNING),
        STOP_PENDING => service.wait_for(STOPPED)?,
        _ => {}
    }
    let result = check(unsafe { StartServiceW(service.0, 0, ptr::null()) });
    if let Err(error) = result {
        if error.raw_os_error() != Some(1056) { // ERROR_SERVICE_ALREADY_RUNNING
            return Err(error);
        }
    }
    service.wait_for(RUNNING)
}

pub fn stop() -> io::Result<()> {
    open_service(QUERY_STATUS | STOP)?.stop()
}

pub fn install_service(
    exe: &Path,
    install_files: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    // Connecting with create-service access checks elevation before touching any files.
    let manager = ServiceHandle::open(unsafe { OpenSCManagerW(ptr::null(), ptr::null(), 3) })?;
    let name = wide(NAME);
    let existing = match ServiceHandle::open(unsafe {
        OpenServiceW(manager.0, name.as_ptr(), SETUP_ACCESS)
    }) {
        Ok(service) => {
            service.stop()?;
            Some(service)
        }
        Err(error) if error.raw_os_error() == Some(NOT_INSTALLED) => None,
        Err(error) => return Err(error),
    };
    install_files()?;

    let command: Vec<_> = ['"' as u16]
        .into_iter()
        .chain(exe.as_os_str().encode_wide())
        .chain(wide("\" --service"))
        .collect();
    let display = wide("Bell Scheduler");
    let dependencies = wide("Audiosrv\0");
    let account = wide("NT AUTHORITY\\LocalService");
    if let Some(service) = existing {
        check(unsafe {
            ChangeServiceConfigW(
                service.0,
                OWN_PROCESS,
                DEMAND_START,
                NORMAL_ERROR,
                command.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                dependencies.as_ptr(),
                account.as_ptr(),
                ptr::null(),
                display.as_ptr(),
            )
        })?;
    } else {
        ServiceHandle::open(unsafe {
            CreateServiceW(
                manager.0,
                name.as_ptr(),
                display.as_ptr(),
                SETUP_ACCESS,
                OWN_PROCESS,
                DEMAND_START,
                NORMAL_ERROR,
                command.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                dependencies.as_ptr(),
                account.as_ptr(),
                ptr::null(),
            )
        })?;
    }
    Ok(())
}
