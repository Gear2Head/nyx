//! The MP4 file: H.264 pictures and AAC sound, written by Media Foundation.

use std::path::Path;

use windows::{
    Win32::{
        Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
        Media::MediaFoundation::{
            IMFMediaType, IMFSample, IMFSinkWriter, MF_LOW_LATENCY, MF_MT_ALL_SAMPLES_INDEPENDENT,
            MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
            MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
            MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
            MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE,
            MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER,
            MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes,
            MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType,
            MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Audio,
            MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_FULL, MFShutdown, MFStartup,
            MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
            MFVideoTransferMatrix_BT709,
        },
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{Error, GUID, HSTRING, Interface, Result},
};

use lantern_audio::TAP_RATE;

use crate::time::{FPS, bitrate};

/// 100 ns units in a second.
const UNITS: i64 = 10_000_000;

/// COM and Media Foundation, for as long as it lives.
pub struct Media(());

impl Media {
    pub fn start() -> Result<Self> {
        // SAFETY: undone in `drop` on the same thread, which never leaves it.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Self(()))
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: the counterparts of `start`.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub struct Film {
    writer: IMFSinkWriter,
    pictures: u32,
    sound: u32,
    /// Frames of sound written.
    heard: i64,
}

impl Film {
    pub fn create(file: &Path, device: &ID3D11Device, (width, height): (u32, u32)) -> Result<Self> {
        // SAFETY: plain calls on live interfaces; what they fill and read outlives them.
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or_else(Error::empty)?;
            manager.ResetDevice(device, token)?;
            let mut options = None;
            MFCreateAttributes(&mut options, 3)?;
            let options = options.ok_or_else(Error::empty)?;
            options.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            // The encoder keeps no pictures back, so the end of the film is not missing.
            options.SetUINT32(&MF_LOW_LATENCY, 1)?;
            options.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(file), None, &options)?;

            let picture = |format| -> Result<IMFMediaType> {
                let kind = kind(&MFMediaType_Video, format)?;
                kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
                kind.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
                kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(kind)
            };
            let h264 = picture(&MFVideoFormat_H264)?;
            h264.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(width, height))?;
            let pictures = writer.AddStream(&h264)?;
            let nv12 = picture(&MFVideoFormat_NV12)?;
            nv12.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            writer.SetInputMediaType(pictures, &nv12, None)?;

            let audio = |format| -> Result<IMFMediaType> {
                let kind = kind(&MFMediaType_Audio, format)?;
                kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, TAP_RATE)?;
                kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(kind)
            };
            let aac = audio(&MFAudioFormat_AAC)?;
            // 192 kbit/s, the most the encoder gives.
            aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
            let sound = writer.AddStream(&aac)?;
            let pcm = audio(&MFAudioFormat_PCM)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, TAP_RATE * 4)?;
            writer.SetInputMediaType(sound, &pcm, None)?;
            writer.BeginWriting()?;
            Ok(Self {
                writer,
                pictures,
                sound,
                heard: 0,
            })
        }
    }

    /// Writes `picture` as frame `frame`. The same one may be written again.
    pub fn show(&self, picture: &ID3D11Texture2D, frame: u64) -> Result<()> {
        let at = |frame: u64| frame as i64 * UNITS / i64::from(FPS);
        // SAFETY: plain calls on live interfaces.
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, picture, 0, false)?;
            // Else the buffer counts as empty.
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            self.write(self.pictures, &sample, at(frame), at(frame + 1))
        }
    }

    /// Writes `samples`, left and right in turn, after the last ones.
    pub fn sound(&mut self, samples: &[i16]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let at = |heard: i64| heard * UNITS / i64::from(TAP_RATE);
        let end = self.heard + (samples.len() / 2) as i64;
        let len = size_of_val(samples) as u32;
        // SAFETY: the buffer holds `len` bytes from Lock to Unlock.
        unsafe {
            let buffer = MFCreateMemoryBuffer(len)?;
            let mut to = std::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), to, len as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            self.write(self.sound, &sample, at(self.heard), at(end))?;
        }
        self.heard = end;
        Ok(())
    }

    /// # Safety
    /// `sample` is complete but for its time.
    unsafe fn write(&self, stream: u32, sample: &IMFSample, from: i64, to: i64) -> Result<()> {
        // SAFETY: live interfaces.
        unsafe {
            sample.SetSampleTime(from)?;
            sample.SetSampleDuration(to - from)?;
            self.writer.WriteSample(stream, sample)
        }
    }

    /// Writes what is left and the index, without which no player opens the file.
    pub fn close(self) -> Result<()> {
        // SAFETY: a live interface.
        unsafe { self.writer.Finalize() }
    }
}

/// Two numbers as Media Foundation keeps them in one.
fn pair(a: u32, b: u32) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}

fn kind(major: &GUID, sub: &GUID) -> Result<IMFMediaType> {
    // SAFETY: plain calls; the ids are static.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        kind.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(kind)
    }
}
