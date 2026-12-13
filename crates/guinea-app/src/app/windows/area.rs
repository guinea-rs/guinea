use std::cell::Cell;
use std::rc::Rc;

use guinea_core::scope::Scope;

use super::{SignalWatch, Size, WindowSignal};
use crate::app::roots;

/// An application's width categories, in logical pixels.
pub trait Breakpoint: Copy + Eq + 'static {
    /// The category for a measured client width.
    fn for_width(width: f64) -> Self;
}

struct WindowArea(Rc<WindowSignal<Option<Size>>>);

fn area(root: Scope) -> Rc<WindowSignal<Option<Size>>> {
    if let Some(signal) = root.try_kept::<WindowArea, _>(|area| area.0.clone()) {
        return signal;
    }
    let signal = Rc::new(WindowSignal::new(None));
    root.keep(WindowArea(signal.clone()));
    signal
}

/// The latest measured client size of the window containing `scope`, in
/// logical pixels. `None` until measured, on a backend that does not report
/// it, or outside a live window root.
pub fn window_area(scope: Scope) -> Option<Size> {
    roots::own(scope)?.try_kept::<WindowArea, _>(|area| area.0.current.get())?
}

/// The category of the latest measured client width. `None` when
/// [`window_area`] is unknown.
pub fn window_breakpoint<B: Breakpoint>(scope: Scope) -> Option<B> {
    window_area(scope).map(|size| B::for_width(size.width))
}

/// Publishes a backend's measured client size on its UI thread.
///
/// Both dimensions must be positive and finite. Unavailable or collapsed
/// sizes do not overwrite the last measurement. A closed scope is ignored.
///
/// # Panics
///
/// If a live `scope` does not belong to a root.
pub fn set_window_area(scope: Scope, size: Size) {
    if !scope.is_alive()
        || !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return;
    }
    let root = roots::own(scope).expect("reporting window area requires a window root");
    area(root).set(root, Some(size));
}

/// A subscription to the window's client size or one of its breakpoints.
/// Dropping it stops notifications. It does not keep the window alive.
#[must_use = "dropping the watch stops window area notifications"]
pub struct WindowAreaWatch {
    _watch: Option<SignalWatch<Option<Size>>>,
}

/// Reports the current size immediately and then on distinct changes.
/// Both registration and notification take place on the window's UI thread.
/// Removed scopes receive no further calls.
pub fn watch_window_area(
    scope: Scope,
    callback: impl Fn(Option<Size>) + 'static,
) -> WindowAreaWatch {
    let watch = if let Some(root) = roots::own(scope) {
        Some(area(root).watch(scope, callback))
    } else {
        if scope.is_alive() {
            callback(None);
        }
        None
    };
    WindowAreaWatch { _watch: watch }
}

/// Reports the current category immediately and then when it changes.
/// Resizing within the same category does not notify the callback.
pub fn watch_window_breakpoint<B: Breakpoint>(
    scope: Scope,
    callback: impl Fn(Option<B>) + 'static,
) -> WindowAreaWatch {
    let last = Cell::new(None);
    watch_window_area(scope, move |size| {
        let next = size.map(|size| B::for_width(size.width));
        if last.replace(Some(next)) != Some(next) {
            callback(next);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::GuineaHost;
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Width {
        Narrow,
        Medium,
        Wide,
    }

    impl Breakpoint for Width {
        fn for_width(width: f64) -> Self {
            match width {
                w if w >= 960.0 => Self::Wide,
                w if w >= 640.0 => Self::Medium,
                _ => Self::Narrow,
            }
        }
    }

    #[test]
    fn window_measurements_are_local_and_category_watches_skip_intermediate_sizes() {
        let host = GuineaHost::new();
        let main = roots::Root::under(&host.context());
        let secondary = roots::Root::under(&host.context());
        let main_page = main.scope().child();
        let other_page = secondary.scope().child();
        assert_eq!(window_area(host.scope()), None);

        let sizes = Rc::new(RefCell::new(Vec::new()));
        let seen = sizes.clone();
        let raw = watch_window_area(main_page, move |size| seen.borrow_mut().push(size));
        let widths = Rc::new(RefCell::new(Vec::new()));
        let seen = widths.clone();
        let projected =
            watch_window_breakpoint(main_page, move |width| seen.borrow_mut().push(width));

        let size = |width| Size {
            width,
            height: 400.0,
        };
        set_window_area(other_page, size(1000.0));
        for width in [
            639.5,
            640.0,
            640.0,
            959.5,
            960.0,
            640.0,
            639.5,
            0.0,
            f64::NAN,
        ] {
            set_window_area(main.scope(), size(width));
        }
        assert_eq!(
            *widths.borrow(),
            [
                None,
                Some(Width::Narrow),
                Some(Width::Medium),
                Some(Width::Wide),
                Some(Width::Medium),
                Some(Width::Narrow)
            ],
        );
        assert_eq!(
            *sizes.borrow(),
            [
                None,
                Some(size(639.5)),
                Some(size(640.0)),
                Some(size(959.5)),
                Some(size(960.0)),
                Some(size(640.0)),
                Some(size(639.5))
            ],
        );
        assert_eq!(window_breakpoint::<Width>(other_page), Some(Width::Wide));
        assert_eq!(window_area(main_page), Some(size(639.5)));

        drop(raw);
        assert_eq!(area(main.scope()).listeners.borrow().len(), 1);
        main_page.remove();
        set_window_area(main.scope(), size(960.0));
        assert_eq!(widths.borrow().len(), 6);
        assert_eq!(window_area(main_page), None);
        drop(projected);
        assert!(area(main.scope()).listeners.borrow().is_empty());
    }
}
