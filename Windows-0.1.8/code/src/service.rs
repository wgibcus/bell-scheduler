use crate::{
    schedule::{Ringer, Schedule, Sound},
    Desk,
};
use chrono::{Local, NaiveDate, Timelike};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};



pub fn schedule_path() -> PathBuf {
    let path = std::env::var_os("BELL_SCHEDULER_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(default_schedule_path);
    std::path::absolute(&path).unwrap_or(path)
}

fn default_schedule_path() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(||r"C:\ProgramData".into()))
        .join("Bell Scheduler/Config/schedule.txt")
}

pub fn load_schedule(path: &Path) -> io::Result<Schedule> {
    Schedule::load(path).or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound && path == default_schedule_path() {
            let legacy = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::home_dir()
                        .unwrap_or_default()
                        .join(".local/share")
                })
                .join("Bell Scheduler/Config/schedule.txt");
            Schedule::load(&legacy)
        } else {
            Err(error)
        }
    })
}

pub fn preferences_path(path: &Path) -> PathBuf {
    path.with_file_name("desktop-settings.json")
}

pub(crate) fn set_browser_password(schedule: &Path) -> io::Result<()> {
    let mut input = io::stdin().lock().lines();
    let password = input.next().transpose()?.unwrap_or_default();
    let repeat = input.next().transpose()?.unwrap_or_default();
    if password != repeat || password.chars().count() < 8 {
        return Err(io::Error::other(
            "Enter the same password twice using at least eight characters.",
        ));
    }
    let _lease = lease(schedule)?
        .ok_or_else(|| io::Error::other("Stop Bell Scheduler before changing its password here."))?;
    let path = preferences_path(schedule);
    let mut prefs = match crate::preferences::Preferences::load(&path) {
        Ok(prefs) => prefs,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error),
    };
    prefs.password = Some(crate::browser::Verifier::new(&password)?);
    prefs.save(&path)?;
    println!("Browser password saved. Browser port is {}.", prefs.port);
    Ok(())
}

fn lease(path: &Path) -> io::Result<Option<File>> {
    let lock = path.with_extension("service.lock");
    fs::create_dir_all(lock.parent().unwrap())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn owns_schedule(path: &Path) -> bool {
    let Ok(file) = File::open(path.with_extension("service.lock")) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

#[derive(Default)]
pub struct Dispatcher {
    ringer: Ringer,
    last: Option<(NaiveDate, u16)>,
}

impl Dispatcher {
    pub fn desktop_due(
        &mut self,
        path: &Path,
        schedule: &Schedule,
        date: NaiveDate,
        minute: u16,
    ) -> io::Result<Vec<(String,Sound)>> {
        if self.last == Some((date, minute)) {
            return Ok(Vec::new());
        }
        let Some(_lease) = lease(path)? else {
            return Ok(Vec::new());
        };
        self.due(path, schedule, date, minute)
    }

    // Both desktop and service hold the schedule lease while recording which minutes were handled.
    fn due(
        &mut self,
        path: &Path,
        schedule: &Schedule,
        date: NaiveDate,
        minute: u16,
    ) -> io::Result<Vec<(String,Sound)>> {
        if self.last == Some((date, minute)) {
            return Ok(Vec::new());
        }
        let journal = path.with_extension("minutes");
        let mut visited = [0_u8; 180];
        let day = date.format("%Y-%m-%d").to_string();
        match fs::read(&journal) {
            Ok(saved) if saved.len() == 190 && &saved[..10] == day.as_bytes() => {
                visited.copy_from_slice(&saved[10..])
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let byte = &mut visited[usize::from(minute / 8)];
        let bit = 1 << (minute % 8);
        if *byte & bit != 0 {
            self.last = Some((date, minute));
            return Ok(Vec::new());
        }
        *byte |= bit;
        let mut file = tempfile::NamedTempFile::new_in(journal.parent().unwrap())?;
        file.write_all(day.as_bytes())?;
        file.write_all(&visited)?;
        file.persist(journal)?;
        self.last = Some((date, minute));
        Ok(self.ringer.due(schedule, date, minute))
    }
}

pub fn run(path: &Path) -> io::Result<()> {
    let _lease = lease(path)?
        .ok_or_else(|| io::Error::other("Bell Scheduler already owns this schedule."))?;
    let stop=path.with_extension("service.stop");
    if stop.exists(){fs::remove_file(&stop)?;}
    let mut app = Desk::new(
        &eframe::egui::Context::default(),
        path.to_owned(),
        None,
        true,
    );
    let mut power_warning = None;
    let mut playback_warning = None;
    let mut dispatch_warning = None;
    loop {
        if crate::scm::stopping(){return Ok(())}
        if stop.exists(){fs::remove_file(&stop)?;return Ok(())}
        app.now = Local::now();
        app.sync_shared_settings();
        app.console_tick();
        if app
            .stop_service_requested
            .is_some_and(|time| time.elapsed() >= Duration::from_secs(1))
        {
            return Ok(());
        }
        app.power
            .update(app.schedule.active || app.console.has_pending_drills(app.now.naive_local()));
        report(&mut power_warning, app.power.warning().map(str::to_owned));
        report(
            &mut playback_warning,
            app.console.playback_warning().map(str::to_owned),
        );
        let minute = (app.now.hour() * 60 + app.now.minute()) as u16;
        match app
            .ringer
            .due(path, &app.schedule, app.now.date_naive(), minute)
        {
            Ok(sounds) => {
                app.console.redback.due(&app.console.prefs.redback, &sounds);
                dispatch_warning = None;
                if sounds.iter().any(|(_,sound)| *sound != Sound::Silent) {
                    app.console.scheduled_bell_start();
                    app.console.stop_microphone();
                    app.audio.send(sounds);
                }
            }
            Err(error) => report(
                &mut dispatch_warning,
                Some(format!("Could not check the schedule: {error}")),
            ),
        }
        app.scheduled_music_tick();
        for error in app.errors.try_iter() {
            eprintln!("{error}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn prepare_web_stop() -> io::Result<()> {
    Ok(())
}

fn report(previous: &mut Option<String>, current: Option<String>) {
    if current != *previous {
        if let Some(message) = &current {
            eprintln!("{message}");
        }
        *previous = current;
    }
}

pub struct Controller {
    pub running: bool,
    changed_at: Instant,
    action: Option<mpsc::Receiver<io::Result<()>>>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            running: false,
            changed_at: Instant::now() - Duration::from_secs(1),
            action: None,
        }
    }
}

impl Controller {
    pub fn busy(&self) -> bool {
        self.action.is_some()
    }

    pub fn refresh(&mut self, path: &Path) -> Option<io::Result<()>> {
        let result = self
            .action
            .as_ref()
            .and_then(|response| match response.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::other(
                    "The service request stopped unexpectedly.",
                ))),
            });
        if result.is_some() || self.changed_at.elapsed() >= Duration::from_secs(1) {
            self.running = owns_schedule(path);
            self.changed_at = Instant::now();
        }
        if result.is_some() {
            self.action = None;
        }
        result
    }

    pub fn toggle(&mut self, path: PathBuf) {
        let (sender, response) = mpsc::channel();
        let stop = self.running;
        self.action = Some(response);
        std::thread::spawn(move || {
            let result = if stop {
                stop_service(&path)
            } else {
                install(&path)
            };
            let _ = sender.send(result);
        });
    }
}

fn stop_service(path:&Path)->io::Result<()> {
 if !crate::scm::configure(false)? {fs::write(path.with_extension("service.stop"),b"stop")?;}
 wait_state(path,false)
}
fn install(path:&Path)->io::Result<()> {
 if path!=default_schedule_path(){return Err(io::Error::other("Use the shared ProgramData schedule for the Windows service."))}
 crate::scm::configure(true)?;
 wait_state(path,true)
}
fn wait_state(path:&Path,on:bool)->io::Result<()> {
 for _ in 0..300 {
  if owns_schedule(path)==on{return Ok(())}
  std::thread::sleep(Duration::from_millis(50));
 }
 Err(io::Error::other("Windows background scheduler did not change state."))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_and_window_do_not_ring_the_same_minute() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedule.txt");
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let schedule = Schedule::initial();
        let (mut desktop, mut service) = (Dispatcher::default(), Dispatcher::default());
        assert_eq!(
            desktop
                .desktop_due(&path, &schedule, day, 540)
                .unwrap()
                .len(),
            1
        );

        let service_lease = lease(&path).unwrap().unwrap();
        assert!(owns_schedule(&path));
        assert!(service.due(&path, &schedule, day, 540).unwrap().is_empty());
        assert!(desktop
            .desktop_due(&path, &schedule, day, 660)
            .unwrap()
            .is_empty());
        assert_eq!(service.due(&path, &schedule, day, 660).unwrap().len(), 1);
        drop(service_lease);
        assert!(desktop
            .desktop_due(&path, &schedule, day, 660)
            .unwrap()
            .is_empty());
        assert_eq!(
            desktop
                .desktop_due(&path, &schedule, day, 690)
                .unwrap()
                .len(),
            1
        );
    }

}

#[cfg(test)]
mod windows_storage_tests {
    #[test]
    fn shared_audio_paths() {
        let root = std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap()).join("Bell Scheduler");
        let library = crate::library::Library::for_schedule(&super::default_schedule_path());
        assert_eq!(library.music, root.join("Music"));
        assert_eq!(library.bells, root.join("Bells"));
    }
}
