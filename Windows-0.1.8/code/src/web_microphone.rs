use crate::{
    audio::Remote,
    microphone::{FeedbackGuard, OutputLevel, FEEDBACK, FRAME},
};
use std::{
    io::{self, Write},
    
    sync::mpsc::{self, SyncSender, TrySendError},
    time::{Duration, Instant},
};

// Five 20 ms frames per browser request, in signed 16-bit mono PCM.
pub(crate) const CHUNK_BYTES: usize = FRAME * 2 * 5;
const INPUT_TIMEOUT: Duration = Duration::from_secs(2);
const OUTPUT_ERROR: &str =
    "The audio output stopped. Check the Bell Scheduler computer’s sound settings.";

#[derive(Default)]
pub(crate) struct WebMicrophone {
    session: Option<Session>,
    stopped: Option<(String, &'static str)>,
}

struct Session {
    owner: String,
    player: crate::audio::Playback,
    queue: SyncSender<Vec<u8>>,
    guard: FeedbackGuard,
    output: OutputLevel,
    last_audio: Instant,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.player.kill();
        let _ = self.player.wait();
    }
}

impl WebMicrophone {
    pub(crate) fn active(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn start(&mut self, owner: String, remote: &Remote) -> io::Result<()> {
        let mut player = remote.play_microphone_pcm().map_err(|error| {
            io::Error::other(format!(
                "Could not open the announcement audio output. {error}"
            ))
        })?;
        let mut audio = player
            .stdin
            .take()
            .expect("microphone player has piped input");
        let (queue, pending) = mpsc::sync_channel::<Vec<u8>>(2);
        std::thread::spawn(move || {
            for pcm in pending {
                if audio.write_all(&pcm).is_err() {
                    break;
                }
            }
        });
        self.session = Some(Session {
            owner,
            player,
            queue,
            guard: FeedbackGuard::new(),
            output: OutputLevel::default(),
            last_audio: Instant::now(),
        });
        Ok(())
    }

    pub(crate) fn tick(&mut self) -> Option<&'static str> {
        let session = self.session.as_mut()?;
        let reason = if !matches!(session.player.try_wait(), Ok(None)) {
            OUTPUT_ERROR
        } else if session.last_audio.elapsed() >= INPUT_TIMEOUT {
            "The microphone connection was interrupted. Start the announcement again."
        } else {
            return None;
        };
        self.stop(reason);
        Some(reason)
    }

    pub(crate) fn audio(&mut self, owner: &str, pcm: Vec<u8>) -> io::Result<()> {
        if !self
            .session
            .as_ref()
            .is_some_and(|session| session.owner == owner)
        {
            let reason = self
                .stopped
                .as_ref()
                .filter(|(prior, _)| prior == owner)
                .map_or("The microphone is no longer live.", |(_, reason)| *reason);
            return Err(io::Error::other(reason));
        }
        let session = self.session.as_mut().unwrap();
        match session.push(pcm) {
            Ok(()) => Ok(()),
            Err(reason) => {
                self.stop(reason);
                Err(io::Error::other(reason))
            }
        }
    }

    pub(crate) fn stop_from_browser(&mut self, owner: &str) {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.owner == owner)
        {
            self.stop("The announcement ended.");
        }
    }

    pub(crate) fn stop(&mut self, reason: &'static str) -> bool {
        if let Some(session) = self.session.take() {
            self.stopped = Some((session.owner.clone(), reason));
            true
        } else {
            false
        }
    }
}

impl Session {
    fn push(&mut self, mut pcm: Vec<u8>) -> Result<(), &'static str> {
        for chunk in pcm.chunks_exact_mut(FRAME * 2) {
            let samples = std::array::from_fn(|index| {
                let offset = index * 2;
                i16::from_le_bytes([chunk[offset], chunk[offset + 1]])
            });
            if self.guard.sustained_tone(&samples) {
                return Err(FEEDBACK);
            }
            for (sample, bytes) in samples.into_iter().zip(chunk.chunks_exact_mut(2)) {
                bytes.copy_from_slice(&self.output.apply(sample, &self.guard).to_le_bytes());
            }
        }
        match self.queue.try_send(pcm) {
            Ok(()) => self.last_audio = Instant::now(),
            // Keep latency bounded if the sound device stalls.
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => return Err(OUTPUT_ERROR),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_cuts_the_stream_and_only_the_owner_can_control_it() {
        let player = crate::helper("drain")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let (queue, pending) = mpsc::sync_channel(2);
        let mut mic = WebMicrophone {
            session: Some(Session {
                owner: "owner".into(),
                player: crate::audio::Playback(player,None),
                queue,
                guard: FeedbackGuard::new(),
                output: OutputLevel::default(),
                last_audio: Instant::now(),
            }),
            stopped: None,
        };
        mic.stop_from_browser("another browser");
        assert!(mic.audio("another browser", vec![0; CHUNK_BYTES]).is_err());
        assert!(mic.active());
        let tone = |offset| {
            (offset..offset + CHUNK_BYTES / 2)
                .flat_map(|sample| {
                    let phase = std::f32::consts::TAU * 1100.0 * sample as f32 / 16000.0;
                    ((phase.sin() * 14000.0) as i16).to_le_bytes()
                })
                .collect()
        };
        mic.audio("owner", tone(0)).unwrap();
        assert_eq!(pending.try_recv().unwrap().len(), CHUNK_BYTES);
        assert_eq!(
            mic.audio("owner", tone(CHUNK_BYTES / 2))
                .unwrap_err()
                .to_string(),
            FEEDBACK
        );
        assert!(!mic.active());
        assert_eq!(
            mic.audio("owner", vec![0; CHUNK_BYTES])
                .unwrap_err()
                .to_string(),
            FEEDBACK
        );
    }
}
