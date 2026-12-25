//! Files dragged over the island. OLE calls this on the main thread while the drag runs; mouse
//! messages do not come then.

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL},
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget,
                IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium,
                RevokeDragDrop,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    },
    core::{Ref, implement},
};

/// The most files taken from one drag.
const MAX_FILES: usize = 64;

/// The paths a drag carries, empty when it carries no files.
fn paths(data: Ref<'_, IDataObject>) -> Vec<PathBuf> {
    let Some(data) = data.as_ref() else {
        return Vec::new();
    };
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: the medium is released once; the drop handle is valid until then.
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None) as usize;
        let found = (0..count.min(MAX_FILES))
            .filter_map(|i| {
                let mut name = vec![0u16; 32_768];
                let length = DragQueryFileW(drop, i as u32, Some(&mut name)) as usize;
                (length > 0).then(|| PathBuf::from(OsString::from_wide(&name[..length])))
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        found
    }
}

#[implement(IDropTarget)]
struct Target;

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let files = paths(data);
        let taken = super::share::entered(files);
        // SAFETY: OLE hands a valid place for the answer.
        unsafe {
            *effect = if taken {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            }
        };
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: as above.
        unsafe {
            *effect = if super::share::dragging() {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            }
        };
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        super::share::left();
        Ok(())
    }

    fn Drop(
        &self,
        _data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        super::share::dropped(POINT { x: at.x, y: at.y });
        // Nyx never moves or deletes what was dragged. SAFETY: as above.
        unsafe { *effect = DROPEFFECT_COPY };
        Ok(())
    }
}

/// Takes drops on `window` until dropped.
pub struct Registered(HWND);

pub fn register(window: HWND) -> Option<Registered> {
    // SAFETY: the window belongs to this thread; OLE may be initialised already.
    unsafe {
        let _ = OleInitialize(None);
        let target: IDropTarget = Target.into();
        RegisterDragDrop(window, &target).ok()?;
    }
    Some(Registered(window))
}

impl std::ops::Drop for Registered {
    fn drop(&mut self) {
        // SAFETY: registered in `register`; a window already gone only fails.
        let _ = unsafe { RevokeDragDrop(self.0) };
    }
}
