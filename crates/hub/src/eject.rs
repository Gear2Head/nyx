//! Ejects a USB drive as "Donanımı Güvenle Kaldır" does: Windows is asked to remove the device the
//! disk sits on, and says no while a file on it is open. Nothing is forced.

use std::{fs::File, os::windows::io::AsRawHandle, os::windows::io::FromRawHandle};

use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Parent, CM_Request_Device_EjectW, CR_SUCCESS, DIGCF_DEVICEINTERFACE,
            DIGCF_PRESENT, HDEVINFO, PNP_VETO_TYPE, PNP_VetoTypeUnknown, SP_DEVICE_INTERFACE_DATA,
            SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
        },
        Foundation::HANDLE,
        Storage::FileSystem::{
            BusTypeUsb, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE,
            GetLogicalDrives, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER,
                IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
                STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
            },
        },
    },
    core::{HSTRING, PCWSTR},
};

/// A drive letter and the disk it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drive {
    letter: char,
    disk: u32,
}

/// Opens a volume or a disk only to ask about it: no right to read or write is taken, so it needs
/// no administrator and holds nothing up.
fn ask(path: &HSTRING) -> Option<File> {
    // SAFETY: the path is a live wide string; the handle is owned by the `File` from here on.
    unsafe {
        let handle = CreateFileW(
            path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;
        Some(File::from_raw_handle(handle.0))
    }
}

/// The number of the disk `of` is or lies on.
fn disk(of: &File) -> Option<u32> {
    let mut number = STORAGE_DEVICE_NUMBER::default();
    let mut returned = 0;
    // SAFETY: the buffer is a live local of the size given.
    unsafe {
        DeviceIoControl(
            HANDLE(of.as_raw_handle()),
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&raw mut number).cast()),
            size_of_val(&number) as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    Some(number.DeviceNumber)
}

fn on_usb(volume: &File) -> bool {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut told = STORAGE_DEVICE_DESCRIPTOR::default();
    let mut returned = 0;
    // SAFETY: both buffers are live locals of the sizes given; what does not fit is left out.
    let asked = unsafe {
        DeviceIoControl(
            HANDLE(volume.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of_val(&query) as u32,
            Some((&raw mut told).cast()),
            size_of_val(&told) as u32,
            Some(&mut returned),
            None,
        )
    };
    asked.is_ok() && told.BusType == BusTypeUsb
}

/// The drives on USB, without the disk Windows runs from.
fn drives() -> Vec<Drive> {
    // SAFETY: a plain query.
    let there = unsafe { GetLogicalDrives() };
    let volume = |letter: char| ask(&HSTRING::from(format!(r"\\.\{letter}:")));
    let windows = std::env::var("SystemDrive")
        .ok()
        .and_then(|drive| drive.chars().next())
        .and_then(volume)
        .and_then(|volume| disk(&volume));
    ('A'..='Z')
        .enumerate()
        .filter(|(at, _)| there & (1 << at) != 0)
        .filter_map(|(_, letter)| {
            let volume = volume(letter)?;
            let disk = on_usb(&volume).then(|| disk(&volume))??;
            (Some(disk) != windows).then_some(Drive { letter, disk })
        })
        .collect()
}

/// The disk that was meant: by its letter, else the only one there is.
fn choose(said: Option<char>, drives: &[Drive]) -> Result<u32, String> {
    if let Some(letter) = said {
        let drive = drives.iter().find(|d| d.letter == letter);
        return drive
            .map(|d| d.disk)
            .ok_or_else(|| format!("{letter}: takılı bir USB sürücüsü değil."));
    }
    let first = drives.first().ok_or("Takılı USB sürücüsü yok.")?;
    if drives.iter().any(|d| d.disk != first.disk) {
        let letters: Vec<String> = drives.iter().map(|d| d.letter.to_string()).collect();
        let one = &letters[0];
        return Err(format!(
            "Birden çok USB sürücüsü var: {}. Harfiyle söyle: \"{one} sürücüsünü çıkar\".",
            letters.join(", ")
        ));
    }
    Ok(first.disk)
}

struct List(HDEVINFO);

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: made by `SetupDiGetClassDevsW`, destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// The device node of disk `number`.
fn node(number: u32) -> Option<u32> {
    let how = DIGCF_PRESENT | DIGCF_DEVICEINTERFACE;
    // SAFETY: the class is a static GUID.
    let list = unsafe { SetupDiGetClassDevsW(Some(&GUID_DEVINTERFACE_DISK), None, None, how) };
    let list = List(list.ok()?);
    for index in 0..256 {
        let mut face = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `face` is a live local with its size set.
        unsafe {
            SetupDiEnumDeviceInterfaces(list.0, None, &GUID_DEVINTERFACE_DISK, index, &mut face)
        }
        .ok()?;
        // The path follows the head of the structure in the same buffer, which starts aligned.
        let mut buffer = [0u32; 512];
        let detail = buffer
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        let mut data = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `detail` points into the buffer whose size goes along, and the path in it ends
        // with a zero.
        let path = unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let size = size_of_val(&buffer) as u32;
            let got = SetupDiGetDeviceInterfaceDetailW(
                list.0,
                &face,
                Some(detail),
                size,
                None,
                Some(&mut data),
            );
            if got.is_err() {
                continue;
            }
            PCWSTR((&raw const (*detail).DevicePath).cast()).to_hstring()
        };
        if ask(&path).and_then(|disk_| disk(&disk_)) == Some(number) {
            return Some(data.DevInst);
        }
    }
    None
}

/// Ejects the USB drive `said` names by its letter, or the only one there is. Windows may block.
pub fn eject(said: Option<char>) -> Result<String, String> {
    let drives = drives();
    let disk = choose(said, &drives)?;
    let letters: Vec<String> = drives
        .iter()
        .filter(|d| d.disk == disk)
        .map(|d| format!("{}:", d.letter))
        .collect();
    let letters = letters.join(", ");
    let node = node(disk).ok_or("Sürücünün aygıtını bulamadım.")?;
    let mut parent = 0;
    // SAFETY: `parent` is a live local.
    if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
        return Err("Sürücünün aygıtını bulamadım.".into());
    }
    let mut why: PNP_VETO_TYPE = PNP_VetoTypeUnknown;
    let mut name = [0u16; 260];
    // SAFETY: both are live locals. With them given, Windows shows no window of its own.
    let done = unsafe { CM_Request_Device_EjectW(parent, Some(&mut why), Some(&mut name), 0) };
    if done == CR_SUCCESS && why == PNP_VetoTypeUnknown {
        Ok(format!("{letters} çıkarıldı, USB'yi çekebilirsin."))
    } else {
        Err(format!(
            "{letters} çıkarılamadı, USB'yi çekme: üstünde açık bir dosya ya da pencere var."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_disk_is_enough_and_two_need_a_letter() {
        let drive = |letter, disk| Drive { letter, disk };
        assert!(choose(None, &[]).unwrap_err().contains("yok"));
        let one = [drive('E', 2), drive('F', 2)];
        assert_eq!(choose(None, &one), Ok(2), "two letters of one disk");
        assert_eq!(choose(Some('F'), &one), Ok(2));
        assert!(choose(Some('C'), &one).unwrap_err().starts_with("C:"));
        let two = [drive('E', 2), drive('G', 3)];
        assert!(choose(None, &two).unwrap_err().contains("E, G"));
        assert_eq!(choose(Some('G'), &two), Ok(3));
    }
}
