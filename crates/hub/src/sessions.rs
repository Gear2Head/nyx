//! The audio sessions of the programs that play here, each with its own volume. The island's mixer,
//! [`crate::loud`] and [`crate::duck`] go through this. Core Audio can block, so all of it runs off
//! the main thread.

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Media::Audio::{
            AudioSessionState, AudioSessionStateActive, AudioSessionStateExpired,
            DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2,
            IMMDevice, ISimpleAudioVolume, eCapture, eRender,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::{GUID, Interface, PWSTR},
};

use crate::{gate, island::volume};

/// Live sessions read at most on one device; far more than anyone has.
const MAX_SESSIONS: usize = 64;

/// One session of another program.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// Names this session alone, on all devices.
    pub id: String,
    /// Names what Windows keeps the volume by, the same after a restart of the program.
    pub key: String,
    /// The program's file name in small letters without ".exe"; empty when it cannot be read.
    pub exe: String,
    /// What the program calls the session, else the program's file name.
    pub name: String,
    /// 0 to 1.
    pub level: f32,
    pub muted: bool,
    /// Plays now; a paused or silent program's session is only inactive.
    pub active: bool,
}

/// The sessions of the other programs; the tests have one without Windows.
pub trait Sessions {
    /// Those on every device in use, without Nyx's own and the system's sounds.
    fn list(&mut self) -> Result<Vec<Session>, String>;
    /// The programs at a microphone now, as [`Session::exe`].
    fn callers(&mut self) -> Vec<String>;
    /// The level now of a session of the last [`Sessions::list`].
    fn level(&self, id: &str) -> Option<f32>;
    /// Changes a session of the last [`Sessions::list`].
    fn set(&mut self, id: &str, level: Option<f32>, mute: Option<bool>) -> Result<(), String>;
}

/// The calling thread's place in the multithreaded apartment.
struct Com;

impl Com {
    fn join() -> Result<Self, String> {
        // SAFETY: left once, in `drop`.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs the successful CoInitializeEx of `join`.
        unsafe { CoUninitialize() };
    }
}

/// [`Sessions`] through Core Audio, for the thread that opened it.
pub struct Speakers {
    /// The volume of each session of the last list. Before the apartment, as it must go first.
    volumes: Vec<(String, ISimpleAudioVolume)>,
    _com: Com,
}

impl Speakers {
    pub fn open() -> Result<Self, String> {
        Ok(Self {
            volumes: Vec::new(),
            _com: Com::join()?,
        })
    }
}

impl Sessions for Speakers {
    fn list(&mut self) -> Result<Vec<Session>, String> {
        self.volumes.clear();
        let mut found = Vec::new();
        // A program may play on another device than the default one, such as a headset.
        for device in endpoints(eRender).map_err(|e| e.message())? {
            // A device just unplugged must not hide the others.
            let _ = walk(&device, |control, state| {
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                    return Ok(());
                };
                // SAFETY: plain queries.
                let (pid, system, level, muted) = unsafe {
                    (
                        control.GetProcessId().unwrap_or(0),
                        control.IsSystemSoundsSession().0 == 0,
                        volume.GetMasterVolume()?,
                        volume.GetMute()?.as_bool(),
                    )
                };
                if system || pid == std::process::id() {
                    return Ok(());
                }
                // SAFETY: Windows hands over a string that `text` frees once.
                let Some(id) = (unsafe { text(control.GetSessionInstanceIdentifier()) }) else {
                    return Ok(());
                };
                // SAFETY: as above.
                let key = unsafe { text(control.GetSessionIdentifier()) }.unwrap_or_default();
                let path = exe_path(pid);
                let stem = path.as_deref().and_then(stem).unwrap_or_default();
                found.push(Session {
                    id: id.clone(),
                    key,
                    exe: stem.to_lowercase(),
                    name: display_name(control).unwrap_or_else(|| stem.to_owned()),
                    level,
                    muted,
                    active: state == AudioSessionStateActive,
                });
                self.volumes.push((id, volume));
                Ok(())
            });
        }
        Ok(found)
    }

    fn callers(&mut self) -> Vec<String> {
        let mut found = Vec::new();
        for device in endpoints(eCapture).unwrap_or_default() {
            let _ = walk(&device, |control, state| {
                // SAFETY: a plain query.
                let pid = unsafe { control.GetProcessId() }.unwrap_or(0);
                if state == AudioSessionStateActive
                    && let Some(path) = exe_path(pid)
                    && let Some(stem) = stem(&path)
                {
                    found.push(stem.to_lowercase());
                }
                Ok(())
            });
        }
        found
    }

    fn level(&self, id: &str) -> Option<f32> {
        let (_, volume) = self.volumes.iter().find(|(one, _)| one == id)?;
        // SAFETY: a plain query.
        unsafe { volume.GetMasterVolume() }.ok()
    }

    fn set(&mut self, id: &str, level: Option<f32>, mute: Option<bool>) -> Result<(), String> {
        gate::pass("app volume")?;
        let volume = self.volumes.iter().find(|(one, _)| one == id);
        let (_, volume) = volume.ok_or("Program kapandı.")?;
        let context = GUID::zeroed();
        // SAFETY: plain calls; the context outlives them.
        unsafe {
            if let Some(level) = level {
                volume.SetMasterVolume(level.clamp(0.0, 1.0), &context)
            } else {
                Ok(())
            }
            .and_then(|()| mute.map_or(Ok(()), |mute| volume.SetMute(mute, &context)))
        }
        .map_err(|e| e.message())
    }
}

/// Every output or input in use, in the calling thread's apartment.
fn endpoints(flow: EDataFlow) -> windows::core::Result<Vec<IMMDevice>> {
    // SAFETY: plain COM calls in this thread's apartment.
    unsafe {
        let all = volume::devices()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        (0..all.GetCount()?).map(|i| all.Item(i)).collect()
    }
}

/// Hands every live session of `device` and its state to `each`, in the calling thread's apartment.
pub fn walk(
    device: &IMMDevice,
    mut each: impl FnMut(&IAudioSessionControl2, AudioSessionState) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    // SAFETY: plain COM calls in this thread's apartment.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let all = manager.GetSessionEnumerator()?;
        let mut live = 0;
        // Windows keeps the expired sessions too, so all are walked and only the live ones count.
        for i in 0..all.GetCount()?.max(0) {
            if live >= MAX_SESSIONS {
                break;
            }
            let Ok(control) = all.GetSession(i) else {
                continue;
            };
            let Ok(control) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let state = control.GetState()?;
            if state == AudioSessionStateExpired {
                continue;
            }
            live += 1;
            each(&control, state)?;
        }
        Ok(())
    }
}

/// A string Windows gave away, freed here.
///
/// # Safety
/// `raw` must come from a call whose caller frees it, and be used nowhere else.
unsafe fn text(raw: windows::core::Result<PWSTR>) -> Option<String> {
    let raw = raw.ok().filter(|raw| !raw.is_null())?;
    // SAFETY: it is terminated and freed once.
    unsafe {
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as _));
        text
    }
}

/// The name the app gave its session, unless it is empty or a resource reference.
pub fn display_name(control: &IAudioSessionControl2) -> Option<String> {
    // SAFETY: Windows hands over a string that `text` frees once.
    unsafe { text(control.GetDisplayName()) }
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty() && !n.starts_with('@'))
}

/// The path of the process's program, unless it cannot be read.
pub fn exe_path(pid: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: the handle is closed below; the buffer and its length are live locals.
    let read = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).and_then(|process: HANDLE| {
            let read = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(process);
            read
        })
    };
    read.ok()
        .map(|()| String::from_utf16_lossy(&buffer[..len as usize]))
}

/// The file name without its folder and extension.
pub fn stem(path: &str) -> Option<&str> {
    let file = path.rsplit(['\\', '/']).next()?;
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    (!stem.is_empty()).then_some(stem)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Sessions that exist only here, changed as Windows would.
    #[derive(Default)]
    pub struct Fake {
        pub all: Vec<Session>,
        /// Every change in its order.
        pub changes: Vec<(String, Option<f32>, Option<bool>)>,
        /// Core Audio does not answer.
        pub broken: bool,
        /// Who is at the microphone.
        pub callers: Vec<String>,
    }

    impl Fake {
        pub fn of(all: Vec<Session>) -> Self {
            Self {
                all,
                ..Self::default()
            }
        }

        pub fn one(&mut self, id: &str) -> &mut Session {
            self.all.iter_mut().find(|s| s.id == id).unwrap()
        }
    }

    impl Sessions for Fake {
        fn list(&mut self) -> Result<Vec<Session>, String> {
            if self.broken {
                return Err("yanıt yok".into());
            }
            Ok(self.all.clone())
        }

        fn callers(&mut self) -> Vec<String> {
            self.callers.clone()
        }

        fn level(&self, id: &str) -> Option<f32> {
            self.all.iter().find(|s| s.id == id).map(|s| s.level)
        }

        fn set(&mut self, id: &str, level: Option<f32>, mute: Option<bool>) -> Result<(), String> {
            self.changes.push((id.to_owned(), level, mute));
            let one = self.all.iter_mut().find(|s| s.id == id).ok_or("kapandı")?;
            one.level = level.unwrap_or(one.level);
            one.muted = mute.unwrap_or(one.muted);
            Ok(())
        }
    }

    /// A session of `exe` that plays at `percent`.
    pub fn plays(id: &str, exe: &str, percent: i32) -> Session {
        Session {
            id: id.into(),
            key: exe.into(),
            exe: exe.into(),
            name: exe.into(),
            level: volume::scalar(percent),
            muted: false,
            active: true,
        }
    }

    #[test]
    fn a_program_is_named_by_its_file() {
        assert_eq!(stem(r"C:\Program Files\VLC\vlc.exe"), Some("vlc"));
        assert_eq!(stem("chrome"), Some("chrome"));
        assert_eq!(stem(r"C:\x\"), None);
    }
}
