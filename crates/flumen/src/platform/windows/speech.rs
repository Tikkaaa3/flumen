//! Spoken reminders, offline, on one background thread, so they queue
//! calmly and never block the window.
//!
//! Windows keeps two lists of voices. Every voice it adds for a language is
//! in the newer one (`Windows.Media.SpeechSynthesis`). The older one (SAPI
//! 5) has only a few of those, but also the voices other companies install.
//! Flumen uses both. A voice skips letters it doesn't know without an
//! error, so [`voice::pick`] looks for one that can read the reminder, and
//! the chime plays when there is none or nothing came out.

use std::sync::{Once, OnceLock, mpsc};
use std::time::Duration;

use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Globalization::{GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SNATIVEDISPLAYNAME};
use windows::Win32::Media::Audio::{
    CALLBACK_EVENT, HWAVEOUT, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, waveOutClose, waveOutOpen,
    waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};
use windows::Win32::Media::Speech::{
    ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SPCAT_VOICES, SPF_DEFAULT,
    SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx,
    CoTaskMemFree,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR, PSTR, PWSTR, Result, w};

use crate::i18n::Lang;
use crate::voice::{self, Voice};

/// Whether Settings can offer a choice of voices here.
pub const HAS_VOICES: bool = true;

/// What to say, for which task title, and with Flumen in which language.
struct Say {
    text: String,
    title: String,
    app: Lang,
}

/// Queues `text`, the reminder of the task `title`, to be spoken with a
/// voice that can read it. Returns at once.
pub fn speak(text: impl Into<String>, title: &str) {
    let say = Say {
        text: text.into(),
        title: title.to_owned(),
        app: crate::i18n::current(),
    };
    if say.text.trim().is_empty() {
        return;
    }
    static WORKER: OnceLock<mpsc::Sender<Say>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Say>();
        let _ = std::thread::Builder::new()
            .name("flumen-tts".into())
            .spawn(move || {
                // SAFETY: the thread is this module's own and lives as long
                // as the app, so COM stays open on it.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                for say in rx {
                    if !spoken(&say) {
                        play(crate::chime::wav());
                    }
                }
            });
        tx
    });
    let _ = worker.send(say);
}

/// Speaks `say` to its end. False when nobody could hear it.
fn spoken(say: &Say) -> bool {
    let voices = voices();
    let chosen = voice::chosen();
    let Some(voice) = voice::pick(&voices, &say.title, say.app, chosen.as_deref()) else {
        return false;
    };
    let done = match newer_voice(&voice.id) {
        Some(_) => synthesize(&voice.id, &say.text).map(|wav| play(&wav)),
        None => speak_older(&voice.id, &say.text).map(|()| true),
    };
    done.unwrap_or_else(|error| {
        log_failure_once(&error);
        false
    })
}

/// Every voice installed, the newer list's first. Slow enough, at some tens
/// of milliseconds, to keep off the window's thread.
pub fn voices() -> Vec<Voice> {
    static COM: Once = Once::new();
    COM.call_once(|| {
        // SAFETY: keeps COM open for threads that didn't start it, for the
        // life of the app; the cookie that would end it is let go.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
    let mut voices = newer_voices().unwrap_or_else(|error| {
        log_failure_once(&error);
        Vec::new()
    });
    for older in older_voices().unwrap_or_default() {
        // Some voices are in both lists, as "Microsoft Zira" and
        // "Microsoft Zira Desktop".
        if !voices
            .iter()
            .any(|each| each.name == older.name && each.tag == older.tag)
        {
            voices.push(older);
        }
    }
    voices
}

fn newer_voices() -> Result<Vec<Voice>> {
    let default = SpeechSynthesizer::DefaultVoice().and_then(|voice| voice.Id());
    let mut voices = Vec::new();
    for voice in SpeechSynthesizer::AllVoices()? {
        let id = voice.Id()?;
        let tag = voice.Language()?.to_string();
        voices.push(Voice {
            default: default.as_ref().is_ok_and(|default| *default == id),
            id: id.to_string(),
            name: voice.DisplayName()?.to_string(),
            language: language_name(&tag),
            tag,
        });
    }
    Ok(voices)
}

/// The newer list's voice `id`, if it is one of them.
fn newer_voice(id: &str) -> Option<windows::Media::SpeechSynthesis::VoiceInformation> {
    SpeechSynthesizer::AllVoices()
        .ok()?
        .into_iter()
        .find(|voice| voice.Id().is_ok_and(|each| each == id))
}

/// The older list's voices, with their tokens.
fn older_tokens() -> Result<Vec<ISpObjectToken>> {
    // SAFETY: COM is open on this thread (see `voices` and `speak`), and
    // each out-pointer is a local that outlives its call.
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        category.SetId(SPCAT_VOICES, false)?;
        let list = category.EnumTokens(PCWSTR::null(), PCWSTR::null())?;
        let mut count = 0;
        list.GetCount(&mut count)?;
        (0..count).map(|at| list.Item(at)).collect()
    }
}

fn older_voices() -> Result<Vec<Voice>> {
    let voice = |token: &ISpObjectToken| -> Result<Voice> {
        // SAFETY: as in `older_tokens`; every string returned is ours to
        // free, which `taken` does.
        let (id, name, languages) = unsafe {
            let about = token.OpenKey(w!("Attributes"))?;
            (
                taken(token.GetId()?),
                taken(about.GetStringValue(w!("Name"))?),
                taken(about.GetStringValue(w!("Language"))?),
            )
        };
        let tag = older_tag(&languages).unwrap_or_default();
        Ok(Voice {
            id,
            name: name.trim_end_matches(" Desktop").to_owned(),
            language: language_name(&tag),
            tag,
            // The older list's default is a leftover of Windows' setup.
            default: false,
        })
    };
    // One broken entry doesn't cost the others.
    Ok(older_tokens()?
        .iter()
        .filter_map(|token| voice(token).ok())
        .filter(|voice| !voice.tag.is_empty())
        .collect())
}

/// The tag of the first language in `languages`, which holds them as
/// hexadecimal numbers, such as `41F` or `409;9`.
fn older_tag(languages: &str) -> Option<String> {
    let first = languages.split(';').next()?.trim();
    let id = u32::from_str_radix(first, 16).ok()?;
    let mut name = [0u16; 85];
    // SAFETY: the buffer is a local of the length the call is told.
    let len = unsafe { LCIDToLocaleName(id, Some(&mut name), 0) };
    text_of(&name, len)
}

/// A language in its own words, or its tag when Windows has no name for it.
fn language_name(tag: &str) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the tag is NUL-terminated and outlives the call, and the
    // buffer is a local of the length the call is told.
    let len = unsafe {
        GetLocaleInfoEx(
            &HSTRING::from(tag),
            LOCALE_SNATIVEDISPLAYNAME,
            Some(&mut name),
        )
    };
    text_of(&name, len).unwrap_or_else(|| tag.to_owned())
}

/// The text of `len` characters, its NUL included, that Windows wrote.
fn text_of(buffer: &[u16], len: i32) -> Option<String> {
    let len = usize::try_from(len).ok()?.checked_sub(1)?;
    (len > 0).then(|| String::from_utf16_lossy(&buffer[..len.min(buffer.len())]))
}

/// The text of a string COM gave away, which is freed.
///
/// # Safety
///
/// `text` is NUL-terminated, from COM's allocator, and not used again.
unsafe fn taken(text: PWSTR) -> String {
    // SAFETY: as this function's own.
    unsafe {
        let said = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as _));
        said
    }
}

/// `text` spoken by the newer list's voice `id`, as a WAV file.
fn synthesize(id: &str, text: &str) -> Result<Vec<u8>> {
    let speaker = SpeechSynthesizer::new()?;
    if let Some(voice) = newer_voice(id) {
        speaker.SetVoice(&voice)?;
    }
    let stream = speaker
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
        .join()?;
    let size = u32::try_from(stream.Size()?).unwrap_or(u32::MAX);
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let read = reader.LoadAsync(size)?.join()?;
    let mut wav = vec![0; read as usize];
    reader.ReadBytes(&mut wav)?;
    Ok(wav)
}

/// Speaks `text` with the older list's voice `id`, to its end.
fn speak_older(id: &str, text: &str) -> Result<()> {
    // SAFETY: COM is open on this thread, and the text is NUL-terminated
    // and outlives the synchronous call.
    unsafe {
        let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        for token in older_tokens()? {
            if taken(token.GetId()?) == id {
                voice.SetVoice(&token)?;
            }
        }
        voice.Speak(&HSTRING::from(text), SPF_DEFAULT.0 as u32, None)
    }
}

/// A WAV file's format and sound, when it holds both. A voice that knew
/// none of the letters leaves the sound out or empty.
fn sound_of(wav: &[u8]) -> Option<(WAVEFORMATEX, &[u8])> {
    let number = |at: usize| Some(u32::from_le_bytes(wav.get(at..at + 4)?.try_into().ok()?));
    let short = |at: usize| Some(u16::from_le_bytes(wav.get(at..at + 2)?.try_into().ok()?));
    if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut format = None;
    let mut at = 12;
    while let Some(name) = wav.get(at..at + 4) {
        let len = number(at + 4)? as usize;
        let body = at + 8;
        match name {
            b"fmt " => {
                format = Some(WAVEFORMATEX {
                    wFormatTag: short(body)?,
                    nChannels: short(body + 2)?,
                    nSamplesPerSec: number(body + 4)?,
                    nAvgBytesPerSec: number(body + 8)?,
                    nBlockAlign: short(body + 12)?,
                    wBitsPerSample: short(body + 14)?,
                    cbSize: 0,
                });
            }
            b"data" => {
                let end = body.saturating_add(len).min(wav.len());
                let sound = &wav[body.min(end)..end];
                return (sound.iter().any(|byte| *byte != 0)).then_some((format?, sound));
            }
            _ => {}
        }
        // Chunks start at even places.
        at = body.checked_add(len)?.checked_add(len % 2)?;
    }
    None
}

/// Plays a WAV file to its end, beside any other sound: the chime at the
/// end of a focus session comes with the reminders held until then, and
/// `play_wav` would cut one of them off. False when nothing was heard.
fn play(wav: &[u8]) -> bool {
    let Some((format, sound)) = sound_of(wav) else {
        return false;
    };
    // SAFETY: an event of this function's own, closed below.
    let Ok(done) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return false;
    };
    let played = play_to(done, &format, sound);
    // SAFETY: the sound is over and its device closed, so nothing sets it.
    let _ = unsafe { CloseHandle(done) };
    played
}

fn play_to(done: HANDLE, format: &WAVEFORMATEX, sound: &[u8]) -> bool {
    let size = size_of::<WAVEHDR>() as u32;
    let length =
        Duration::from_millis(sound.len() as u64 * 1000 / u64::from(format.nAvgBytesPerSec.max(1)));
    let mut device = HWAVEOUT::default();
    // SAFETY: `format`, `sound` and `header` outlive the device, which is
    // reset and closed before they go; Windows only reads the sound.
    unsafe {
        let opened = waveOutOpen(
            Some(&mut device),
            WAVE_MAPPER,
            format,
            Some(done.0 as usize),
            None,
            CALLBACK_EVENT,
        );
        if opened != 0 {
            return false;
        }
        // Opening sets the event too.
        WaitForSingleObject(done, 0);
        let mut header = WAVEHDR {
            lpData: PSTR(sound.as_ptr().cast_mut()),
            dwBufferLength: sound.len() as u32,
            ..Default::default()
        };
        let mut played = waveOutPrepareHeader(device, &mut header, size) == 0;
        if played {
            played = waveOutWrite(device, &mut header, size) == 0;
            if played {
                // A device that is unplugged may never say it is done.
                let limit = length + Duration::from_secs(5);
                played = WaitForSingleObject(done, limit.as_millis() as u32) == WAIT_OBJECT_0;
            }
            waveOutReset(device);
            waveOutUnprepareHeader(device, &mut header, size);
        }
        waveOutClose(device);
        played
    }
}

/// Opens Windows' settings for speech, where voices are added.
pub fn open_voice_settings() {
    if let Err(error) = super::open_shell("ms-settings:speech") {
        eprintln!("flumen: Windows' speech settings didn't open: {error}");
    }
}

fn log_failure_once(error: &windows::core::Error) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| eprintln!("flumen: a reminder couldn't be spoken: {error}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_sound_and_an_empty_file_is_none() {
        let wav = crate::chime::wav();
        let (format, sound) = sound_of(wav).expect("the chime is heard");
        assert_eq!({ format.nChannels }, 1);
        assert_eq!({ format.wBitsPerSample }, 16);
        assert_eq!(sound.len(), wav.len() - 44);
        // What a voice gives for letters it doesn't know.
        assert!(sound_of(&wav[..44]).is_none());
        assert!(sound_of(&[&wav[..44], &[0; 400]].concat()).is_none());
        assert!(sound_of(b"").is_none());
        assert!(sound_of(&wav[..20]).is_none());
        // A length past the file's end takes what is there.
        let mut long = wav[..100].to_vec();
        long[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(sound_of(&long).map(|(_, sound)| sound.len()), Some(56));
    }

    #[test]
    fn the_older_lists_languages_are_read() {
        assert_eq!(older_tag("41F").as_deref(), Some("tr-TR"));
        assert_eq!(older_tag("409;9").as_deref(), Some("en-US"));
        assert_eq!(older_tag(""), None);
        assert_eq!(older_tag("voice"), None);
        assert_eq!(language_name("tr-TR"), "Türkçe (Türkiye)");
    }

    /// Whatever voices this PC has, each reads its own language into a
    /// sound, and the list holds none twice. Plays nothing.
    #[test]
    fn the_voices_installed_can_be_used() {
        let voices = voices();
        for voice in &voices {
            assert!(!voice.id.is_empty() && !voice.tag.is_empty(), "{voice:?}");
            let same = |each: &&Voice| each.id == voice.id;
            assert_eq!(voices.iter().filter(same).count(), 1);
            if newer_voice(&voice.id).is_some() {
                let wav = synthesize(&voice.id, "12345").expect("a sound");
                assert!(sound_of(&wav).is_some(), "{voice:?} says numbers");
            }
        }
    }
}
