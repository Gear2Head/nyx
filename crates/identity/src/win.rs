//! What Windows gives: DPAPI and the camera through Media Foundation.

use image::RgbImage;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::PCWSTR;

use crate::store::Sealer;

/// Ties the files to Nyx, so another program's plain DPAPI call does not open them.
const ENTROPY: &[u8] = b"GearTech Nyx Identity";

/// DPAPI: only this Windows user on this PC can open what it sealed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dpapi;

fn dpapi(data: &[u8], seal: bool) -> Result<Vec<u8>, String> {
    let blob = |bytes: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let input = blob(data);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input blobs point into slices that live through the call, which only reads
    // them; the output is LocalFree'd below once copied.
    unsafe {
        if seal {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .map_err(|e| e.message())?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(bytes)
    }
}

impl Sealer for Dpapi {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
        dpapi(plain, true)
    }
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        dpapi(sealed, false)
    }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// The first camera, open while this lives; its light is on meanwhile. Use it on one thread.
pub struct Camera {
    reader: IMFSourceReader,
    source: IMFMediaSource,
    width: u32,
    height: u32,
    /// Bytes from a row to the one under it; negative when the rows come bottom up.
    stride: i32,
}

fn first_device() -> windows::core::Result<Option<IMFMediaSource>> {
    // SAFETY: the array MFEnumDeviceSources makes holds `count` owned activators; each is taken
    // out once and the array freed.
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let Some(attributes) = attributes else {
            return Ok(None);
        };
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let mut devices: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        MFEnumDeviceSources(&attributes, &mut devices, &mut count)?;
        if devices.is_null() {
            return Ok(None);
        }
        let found: Vec<IMFActivate> = (0..count as usize)
            .filter_map(|i| devices.add(i).read())
            .collect();
        CoTaskMemFree(Some(devices.cast()));
        found
            .first()
            .map(|device| device.ActivateObject::<IMFMediaSource>())
            .transpose()
    }
}

impl Camera {
    pub fn open() -> Result<Self, String> {
        // SAFETY: COM and Media Foundation are started before their objects; both stay started
        // for the thread and the process.
        unsafe {
            // Already started another way is fine too.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(|e| e.message())?;
        }
        let source = first_device()
            .map_err(|e| e.message())?
            .ok_or("Kamera bulunamadı.")?;
        Self::read(source).map_err(|e| format!("Kamera açılamadı: {}", e.message()))
    }

    fn read(source: IMFMediaSource) -> windows::core::Result<Self> {
        // SAFETY: every object lives in this function or in the returned camera.
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            if let Some(attributes) = &attributes {
                // Lets the reader turn whatever the camera sends into RGB32.
                attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            }
            let reader = MFCreateSourceReaderFromMediaSource(&source, attributes.as_ref())?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
            let made = reader.GetCurrentMediaType(VIDEO)?;
            let size = made.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            let stride = made
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map_or(width as i32 * 4, |stride| stride as i32);
            Ok(Self {
                reader,
                source,
                width,
                height,
                stride,
            })
        }
    }

    /// The next picture; waits for the camera.
    pub fn frame(&mut self) -> Result<RgbImage, String> {
        // A camera that only starts sends a few empty samples first.
        for _ in 0..30 {
            let mut sample = None;
            let mut flags = 0;
            // SAFETY: the out values live through the call.
            unsafe {
                self.reader
                    .ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))
            }
            .map_err(|e| e.message())?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            if let Some(sample) = sample {
                return self.picture(&sample);
            }
        }
        Err("Kameradan görüntü gelmedi.".into())
    }

    fn picture(&self, sample: &IMFSample) -> Result<RgbImage, String> {
        let row = self.width as usize * 4;
        let step = self.stride.unsigned_abs() as usize;
        // SAFETY: the buffer stays locked while its bytes are read, and `length` bounds them.
        unsafe {
            let buffer = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| e.message())?;
            let mut data = std::ptr::null_mut();
            let mut length = 0;
            buffer
                .Lock(&mut data, None, Some(&mut length))
                .map_err(|e| e.message())?;
            let bytes = std::slice::from_raw_parts(data, length as usize);
            let fits = self.height > 0 && step >= row && bytes.len() >= step * self.height as usize;
            let picture = fits.then(|| {
                RgbImage::from_fn(self.width, self.height, |x, y| {
                    let y = if self.stride < 0 {
                        self.height - 1 - y
                    } else {
                        y
                    };
                    let at = y as usize * step + x as usize * 4;
                    image::Rgb([bytes[at + 2], bytes[at + 1], bytes[at]])
                })
            });
            let _ = buffer.Unlock();
            picture.ok_or_else(|| "Kamera beklenmeyen bir görüntü verdi.".into())
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        // SAFETY: shutting the source down turns the camera off.
        unsafe {
            let _ = self.source.Shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trips_and_hides() {
        let secret = b"not a real face";
        let sealed = Dpapi.seal(secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret));
        assert_eq!(Dpapi.open(&sealed).unwrap(), secret);
        assert!(Dpapi.open(b"garbage").is_err());
    }
}
