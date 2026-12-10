//! The "…" of text that is cut short. DirectWrite's own takes 17 KB each, and every text style
//! has one, whether its text is ever cut or not (the dock's panels: a hundred and more). So
//! styles get this one, which has DirectWrite make its own when it is first wanted.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nf-dwrite-idwritefactory-createellipsistrimmingsign>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nn-dwrite-idwriteinlineobject>

use std::sync::OnceLock;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_BREAK_CONDITION, DWRITE_INLINE_OBJECT_METRICS, DWRITE_OVERHANG_METRICS, IDWriteFactory,
    IDWriteInlineObject, IDWriteInlineObject_Impl, IDWriteTextRenderer,
};
use windows::core::{BOOL, IUnknown, Ref, implement};

use crate::{Font, Result};

#[implement(IDWriteInlineObject)]
pub(crate) struct Ellipsis {
    dwrite: IDWriteFactory,
    /// What it is written in. Not the style's own format, which holds this.
    font: Font,
    real: OnceLock<Option<IDWriteInlineObject>>,
}

impl Ellipsis {
    pub fn sign(dwrite: &IDWriteFactory, font: Font) -> IDWriteInlineObject {
        Self {
            dwrite: dwrite.clone(),
            font,
            real: OnceLock::new(),
        }
        .into()
    }

    fn real(&self) -> Result<&IDWriteInlineObject> {
        let make = || {
            let format = self.font.format(&self.dwrite).ok()?;
            // SAFETY: a live factory and format; the sign keeps what it needs of the format.
            unsafe { self.dwrite.CreateEllipsisTrimmingSign(&format) }.ok()
        };
        let real = self.real.get_or_init(make).as_ref();
        real.ok_or_else(|| E_FAIL.into())
    }
}

impl IDWriteInlineObject_Impl for Ellipsis_Impl {
    fn Draw(
        &self,
        context: *const core::ffi::c_void,
        renderer: Ref<IDWriteTextRenderer>,
        x: f32,
        y: f32,
        sideways: BOOL,
        right_to_left: BOOL,
        effect: Ref<IUnknown>,
    ) -> Result<()> {
        let real = self.real()?;
        // SAFETY: passes on what DirectWrite passed, all of it valid during this call.
        unsafe {
            real.Draw(
                Some(context),
                renderer.as_ref(),
                x,
                y,
                sideways.as_bool(),
                right_to_left.as_bool(),
                effect.as_ref(),
            )
        }
    }

    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        // SAFETY: a live object.
        unsafe { self.real()?.GetMetrics() }
    }

    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        // SAFETY: a live object.
        unsafe { self.real()?.GetOverhangMetrics() }
    }

    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        // SAFETY: DirectWrite's own out-pointers, valid during this call.
        unsafe { self.real()?.GetBreakConditions(before, after) }
    }
}
