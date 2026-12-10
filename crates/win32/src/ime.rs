//! Where the input method's window (Chinese, Japanese, Korean) opens: at the caret we draw
//! ourselves. What it composes arrives as ordinary characters.
//! <https://learn.microsoft.com/en-us/windows/win32/api/imm/nf-imm-immsetcompositionwindow>

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::Ime::{
    CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
};

use crate::Win;

/// `x`, `y`: the caret's top left in client pixels.
pub fn place(win: Win, x: i32, y: i32) {
    let form = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT { x, y },
        ..Default::default()
    };
    // SAFETY: our own window; the context is released before returning; `form` outlives the call.
    unsafe {
        let h = win.hwnd().raw();
        let c = ImmGetContext(h);
        if c.is_invalid() {
            return;
        }
        let _ = ImmSetCompositionWindow(c, &form);
        let _ = ImmReleaseContext(h, c);
    }
}
