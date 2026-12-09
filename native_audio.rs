use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSData, NSURL};
use std::{
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
};

#[link(name = "AVFoundation", kind = "framework")]
extern "C" {}

pub struct Player(Retained<AnyObject>);

impl Player {
    pub fn open(path: &Path) -> Result<Self, String> {
        let message = |reason| format!("{}: {reason}", path.display());
        if super::music::encrypted_id3(path).map_err(|e| e.to_string())? {
            return Err(message("Encrypted audio is not supported."));
        }
        let url = NSURL::from_file_path(path).ok_or_else(|| message("Invalid file path."))?;
        unsafe {
            let asset: Option<Retained<AnyObject>> = msg_send![class!(AVURLAsset), URLAssetWithURL: &*url, options: std::ptr::null::<AnyObject>()];
            if asset
                .as_ref()
                .is_some_and(|asset| msg_send![&**asset, hasProtectedContent])
            {
                return Err(message("Protected audio is not supported."));
            }
            let allocated: objc2::rc::Allocated<AnyObject> =
                msg_send![class!(AVAudioPlayer), alloc];
            let player: Option<Retained<AnyObject>> = msg_send![allocated, initWithContentsOfURL: &*url, error: std::ptr::null_mut::<*mut AnyObject>()];
            Self::valid(player)
                .ok_or_else(|| message("This audio is unreadable, unsupported, or encrypted."))
        }
    }

    pub fn from_wave(bytes: &[u8]) -> Option<Self> {
        let data = NSData::with_bytes(bytes);
        unsafe {
            let allocated: objc2::rc::Allocated<AnyObject> =
                msg_send![class!(AVAudioPlayer), alloc];
            let player = msg_send![allocated, initWithData: &*data, error: std::ptr::null_mut::<*mut AnyObject>()];
            Self::valid(player)
        }
    }

    fn valid(player: Option<Retained<AnyObject>>) -> Option<Self> {
        player.map(Self).filter(|p| {
            let duration = p.duration();
            duration.is_finite() && duration > 0.0
        })
    }

    pub fn play(&self, from: f64, repeat: bool) -> bool {
        unsafe {
            let _: () = msg_send![&*self.0, setCurrentTime: from];
            let _: () = msg_send![&*self.0, setNumberOfLoops: if repeat {-1_isize} else {0}];
            msg_send![&*self.0, play]
        }
    }

    pub fn playing(&self) -> bool {
        unsafe { msg_send![&*self.0, isPlaying] }
    }

    pub fn position(&self) -> f64 {
        unsafe { msg_send![&*self.0, currentTime] }
    }

    pub fn duration(&self) -> f64 {
        unsafe { msg_send![&*self.0, duration] }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.0, stop];
        }
    }
}

pub fn speak(message: &str) -> std::io::Result<Child> {
    // The system default can report success while generating silent audio.
    let mut child = Command::new("/usr/bin/say")
        .args(["-v", "Samantha", "-f", "-"])
        .stdin(Stdio::piped())
        .spawn()?;
    if let Err(error) = child.stdin.take().unwrap().write_all(message.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

pub fn pick(folder: bool) -> Result<Option<std::path::PathBuf>, String> {
    let script = if folder {
        "POSIX path of (choose folder with prompt \"Choose a music folder\")"
    } else {
        "POSIX path of (choose file with prompt \"Choose an audio file\")"
    };
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return if error.contains("(-128)") {
            Ok(None)
        } else {
            Err(error.into_owned())
        };
    }
    let path = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    Ok(Some(path.strip_suffix('\n').unwrap_or(&path).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_audio_and_rejects_encrypted_id3() {
        let directory =
            std::env::temp_dir().join(format!("bell-audio-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let wave = directory.join("bell.wav");
        let bytes = crate::schedule::wave(0);
        std::fs::write(&wave, &bytes).unwrap();
        let encrypted = directory.join("encrypted.mp3");
        std::fs::write(&encrypted, b"ID3\x04\0\0\0\0\0\x0bTIT2\0\0\0\x01\0\x04\0").unwrap();
        let valid = Player::open(&wave).map(|p| p.duration());
        let protected = Player::open(&encrypted).err();
        std::fs::remove_dir_all(directory).unwrap();
        assert!(valid.unwrap() > 1.0);
        assert!(protected.unwrap().contains("Encrypted audio"));
        assert!(Player::from_wave(&bytes).is_some());
    }
}
