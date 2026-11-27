//! Offline Windows speech synthesis (SAPI 5) on a single dedicated background
//! thread, so spoken task reminders queue calmly and never block the UI.

use std::sync::{Once, OnceLock, mpsc};

use windows::Win32::Media::Speech::{ISpVoice, SPF_DEFAULT, SpVoice};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::PCWSTR;

/// Queues `text` to be spoken aloud offline via Windows SAPI on a background
/// thread. Returns immediately without blocking the UI.
pub fn speak(text: impl Into<String>) {
    let text = text.into();
    if text.trim().is_empty() {
        return;
    }
    static WORKER: OnceLock<mpsc::Sender<String>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<String>();
        let _ = std::thread::Builder::new()
            .name("flumen-tts".into())
            .spawn(move || speech_loop(rx));
        tx
    });
    let _ = tx.send(text);
}

fn speech_loop(rx: mpsc::Receiver<String>) {
    // SAFETY: COM is initialized on this dedicated apartment thread and
    // uninitialized before the thread exits.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if hr.is_err() {
        log_speech_failure_once(&windows::core::Error::from(hr));
        return;
    }
    // SAFETY: COM is initialized; SpVoice is Windows' built-in offline TTS.
    let voice: windows::core::Result<ISpVoice> =
        unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) };
    match voice {
        Ok(voice) => {
            while let Ok(text) = rx.recv() {
                let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                // SAFETY: `wide` is NUL-terminated and outlives the synchronous Speak call.
                let result =
                    unsafe { voice.Speak(PCWSTR(wide.as_ptr()), SPF_DEFAULT.0 as u32, None) };
                if let Err(error) = result {
                    log_speech_failure_once(&error);
                }
            }
        }
        Err(error) => log_speech_failure_once(&error),
    }
    // SAFETY: Matches successful CoInitializeEx on this thread.
    unsafe { CoUninitialize() };
}

fn log_speech_failure_once(error: &windows::core::Error) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| eprintln!("flumen: speech synthesis failed: {error}"));
}
