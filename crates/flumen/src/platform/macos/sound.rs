//! The chime and the spoken reminders.

use std::cell::RefCell;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSSound;
use objc2_foundation::NSData;

thread_local! {
    /// The sound playing, which stops when it is let go.
    static PLAYING: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
}

/// Plays `wav` without waiting for its end, in place of one that still
/// plays. Whether it started. Main thread only.
pub fn play_wav(wav: &'static [u8]) -> bool {
    let sound = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(wav));
    PLAYING.with_borrow_mut(|playing| {
        if let Some(before) = playing.take() {
            before.stop();
        }
        *playing = sound;
        playing.as_ref().is_some_and(|sound| sound.play())
    })
}

/// Whether Settings can offer a choice of voices here. A Mac speaks with
/// the one picked in System Settings.
pub const HAS_VOICES: bool = false;

pub fn voices() -> Vec<crate::voice::Voice> {
    Vec::new()
}

pub fn open_voice_settings() {}

/// Speaks `text` with the voice picked in System Settings, after what is
/// spoken already. Returns at once.
pub fn speak(text: impl Into<String>, _title: &str) {
    let text = text.into();
    if text.trim().is_empty() {
        return;
    }
    static WORKER: OnceLock<mpsc::Sender<String>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<String>();
        let _ = std::thread::Builder::new()
            .name("flumen-tts".into())
            .spawn(move || {
                for text in rx {
                    if let Err(error) = say(&text) {
                        eprintln!("flumen: a reminder couldn't be spoken: {error}");
                    }
                }
            });
        tx
    });
    let _ = worker.send(text);
}

/// Runs the system's own `say`. The text goes in as its input, so no title
/// can be read as one of its options.
fn say(text: &str) -> std::io::Result<()> {
    let mut say = Command::new("/usr/bin/say")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = say.stdin.take() {
        input.write_all(text.as_bytes())?;
    }
    say.wait()?;
    Ok(())
}
