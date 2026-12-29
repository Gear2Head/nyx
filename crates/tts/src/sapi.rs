//! The Windows voice (OneCore, "Microsoft Tolga" for Turkish), the last fallback: always there.

use std::thread;
use std::time::Duration;

use windows::Foundation::{AsyncStatus, IAsyncOperation};
use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};
use windows::Storage::Streams::DataReader;
use windows::core::{HSTRING, RuntimeType};

use nyx_lang::Language;

/// A sentence of Windows speech is far below this.
const MAX_WAV: u64 = 16 << 20;

/// Speaks `text` in the first voice of `language`, else the default one, into mono samples and their
/// rate. `stopped` cancels it.
pub fn synthesize(
    text: &str,
    language: Language,
    speed: f64,
    pitch: f64,
    stopped: &dyn Fn() -> bool,
) -> Result<(Vec<i16>, u32), String> {
    run(text, language, speed, pitch, stopped).map_err(|e| e.message())
}

/// Waits for `op`, polling so a stop cancels it instead of waiting it out.
fn wait<T: RuntimeType + 'static>(
    op: IAsyncOperation<T>,
    stopped: &dyn Fn() -> bool,
) -> windows::core::Result<T> {
    loop {
        match op.Status()? {
            AsyncStatus::Started if stopped() => {
                let _ = op.Cancel();
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(-1),
                    "durduruldu",
                ));
            }
            AsyncStatus::Started => thread::sleep(Duration::from_millis(5)),
            _ => return op.GetResults(),
        }
    }
}

/// Whether Windows has a voice for `language`; a look that fails is no missing voice.
pub fn has(language: Language) -> bool {
    !matches!(voice_of(language), Ok(None))
}

fn voice_of(language: Language) -> windows::core::Result<Option<VoiceInformation>> {
    Ok(SpeechSynthesizer::AllVoices()?.into_iter().find(|voice| {
        voice
            .Language()
            .is_ok_and(|l| Language::from_tag(&l.to_string_lossy()) == Some(language))
    }))
}

fn run(
    text: &str,
    language: Language,
    speed: f64,
    pitch: f64,
    stopped: &dyn Fn() -> bool,
) -> windows::core::Result<(Vec<i16>, u32)> {
    let synth = SpeechSynthesizer::new()?;
    if let Some(voice) = voice_of(language)? {
        synth.SetVoice(&voice)?;
    }
    let options = synth.Options()?;
    options.SetSpeakingRate(speed.clamp(0.5, 6.0))?;
    options.SetAudioPitch(pitch.clamp(0.0, 2.0))?;
    let stream = wait(
        synth.SynthesizeTextToStreamAsync(&HSTRING::from(text))?,
        stopped,
    )?;
    let size = stream.Size()?.min(MAX_WAV);
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    wait(reader.LoadAsync(size as u32)?, stopped)?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    parse_wav(&bytes).ok_or_else(|| windows::core::Error::new(windows::core::HRESULT(-1), "WAV"))
}

/// 16-bit PCM WAV to its first channel and rate.
pub fn parse_wav(bytes: &[u8]) -> Option<(Vec<i16>, u32)> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let mut at = 12;
    let mut format = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(at + 4)? as usize;
        let body = at + 8;
        if id == b"fmt " {
            let (tag, channels, rate, bits) = (
                u16_at(body)?,
                u16_at(body + 2)?,
                u32_at(body + 4)?,
                u16_at(body + 14)?,
            );
            // 1 is PCM, 0xFFFE is extensible, which Windows uses for plain PCM too.
            if !matches!(tag, 1 | 0xFFFE) || bits != 16 || channels == 0 {
                return None;
            }
            format = Some((usize::from(channels), rate));
        } else if id == b"data" {
            let (channels, rate) = format?;
            let data = bytes.get(body..(body + size).min(bytes.len()))?;
            let samples = data
                .chunks_exact(2 * channels)
                .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
                .collect();
            return Some((samples, rate));
        }
        at = body + size + (size & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        out.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        out.extend_from_slice(b"fmt \x10\0\0\0");
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&22_050u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(2 * channels).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn wav_gives_the_first_channel_and_rate() {
        assert_eq!(
            parse_wav(&wav(1, &[1, -2, 3])),
            Some((vec![1, -2, 3], 22_050))
        );
        assert_eq!(
            parse_wav(&wav(2, &[1, 9, -2, 9])),
            Some((vec![1, -2], 22_050))
        );
        assert_eq!(parse_wav(b"RIFF"), None);
        let mut truncated = wav(1, &[1, 2, 3]);
        truncated.truncate(truncated.len() - 3);
        assert_eq!(parse_wav(&truncated), Some((vec![1], 22_050)));
    }

    #[test]
    #[ignore = "speaks through the Windows voice; run by hand"]
    fn windows_voice_speaks_turkish() {
        let (samples, rate) = synthesize(
            "Tamam, ışıkları kıstım.",
            Language::Turkish,
            1.0,
            1.0,
            &|| false,
        )
        .expect("speech");
        assert!(rate >= 8000);
        assert!(samples.len() > rate as usize / 2);
    }

    #[test]
    #[ignore = "speaks through the Windows voice; run by hand"]
    fn windows_voice_speaks_english() {
        let text = "Okay, I dimmed the lights.";
        let (samples, rate) =
            synthesize(text, Language::English, 1.0, 1.0, &|| false).expect("speech");
        assert!(samples.len() > rate as usize / 2);
    }
}
