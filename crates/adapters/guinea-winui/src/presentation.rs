//! Native window observations without changing the window procedure owner.
use guinea_app::app::windows::{Size, set_presentation, set_window_area};
use guinea_core::scope::Scope;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, IsIconic, IsWindowVisible, WM_DPICHANGED, WM_NCDESTROY,
            WM_SHOWWINDOW, WM_SIZE, WM_WINDOWPOSCHANGED,
        },
    },
};

pub(crate) struct Observation {
    hwnd: HWND,
    scope: Box<Scope>,
}
impl Observation {
    pub fn install(hwnd: HWND, scope: Scope) -> std::io::Result<Self> {
        let observation = Self {
            hwnd,
            scope: Box::new(scope),
        };
        let id = &*observation.scope as *const Scope as usize;
        // The scope box stays pinned until Drop removes this UI-thread subclass.
        if unsafe { SetWindowSubclass(hwnd, Some(observe), id, id) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        publish(hwnd, scope);
        Ok(observation)
    }
}
impl Drop for Observation {
    fn drop(&mut self) {
        unsafe {
            RemoveWindowSubclass(
                self.hwnd,
                Some(observe),
                &*self.scope as *const Scope as usize,
            );
        }
    }
}
fn publish(hwnd: HWND, scope: Scope) {
    if scope.is_alive() {
        if let Some(size) = client_area(hwnd) {
            set_window_area(scope, size);
        }
        set_presentation(
            scope,
            unsafe { IsWindowVisible(hwnd) } != 0,
            unsafe { IsIconic(hwnd) } != 0,
        );
    }
}

fn client_area(hwnd: HWND) -> Option<Size> {
    if unsafe { IsIconic(hwnd) } != 0 {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return None;
    }
    let scale = f64::from(dpi) / 96.0;
    Some(Size {
        width: f64::from(rect.right - rect.left) / scale,
        height: f64::from(rect.bottom - rect.top) / scale,
    })
}
unsafe extern "system" fn observe(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // Copy before dispatch: downstream code or callbacks may remove the scope
    // and its observation. Never access data again after invoking other code.
    let scope = unsafe { *(data as *const Scope) };
    if msg == WM_NCDESTROY {
        unsafe {
            RemoveWindowSubclass(hwnd, Some(observe), id);
        }
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    if matches!(
        msg,
        WM_SHOWWINDOW | WM_SIZE | WM_WINDOWPOSCHANGED | WM_DPICHANGED | WM_NCDESTROY
    ) {
        let reported = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if msg == WM_NCDESTROY {
                if scope.is_alive() {
                    set_presentation(scope, false, false);
                }
            } else {
                publish(hwnd, scope);
            }
        }));
        if reported.is_err() {
            tracing::error!("window observation callback panicked");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use guinea_app::{
        app::{GuineaHost, roots::Root},
        feature::ScopeContext,
    };
    use std::{cell::RefCell, ptr::null_mut, rc::Rc};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    #[test]
    #[ignore = "requires a Windows desktop; creates an offscreen non-activating test window"]
    fn native_show_hide_minimize_and_restore_report_distinct_values() {
        let host = GuineaHost::new();
        let root = Root::under(&host.context());
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                windows_sys::w!("STATIC"),
                windows_sys::w!("Guinea presentation test"),
                WS_POPUP,
                -30000,
                -30000,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        assert!(!hwnd.is_null());
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        let _window = Window(hwnd);
        let observation = Observation::install(hwnd, root.scope()).unwrap();
        let width = |physical| f64::from(physical) * 96.0 / f64::from(unsafe { GetDpiForWindow(hwnd) });
        let area = || guinea_app::app::windows::window_area(root.scope());
        assert_eq!(area().unwrap().width, width(1));
        assert_ne!(
            unsafe { SetWindowPos(hwnd, null_mut(), 0, 0, 640, 480, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) },
            0,
        );
        let resized = area().unwrap();
        assert!((resized.width - width(640)).abs() < 1e-9);
        assert!((resized.height - width(480)).abs() < 1e-9);
        assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let copy = seen.clone();
        ScopeContext::new(root.scope().child())
            .on_window_presented(move |v| copy.borrow_mut().push(v));
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            ShowWindow(hwnd, SW_HIDE);
        }
        assert_eq!(area(), Some(resized), "minimizing must retain the last client size");
        assert_eq!(&*seen.borrow(), &[false, true, false]);
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        assert_eq!(&*seen.borrow(), &[false, true, false, true]);
        drop(observation);
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        assert_eq!(&*seen.borrow(), &[false, true, false, true]);
    }
}
