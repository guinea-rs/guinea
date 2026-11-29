//! guinea on windows-reactor: what a view is, how a segment is mounted, and
//! what a view reads state through.
//!
//! It has a run loop again. Under the render-and-hook API there was nowhere to
//! put the application, so installing it happened inside the first render and
//! this backend never labelled its root; a window is a component root now, and
//! [`run`] is an ordinary `run` like the other four backends have.
//!
//! Empty off Windows, so a workspace that holds it still builds there.

#![cfg(windows)]

extern crate self as guinea_winui;

mod devtools;
mod dispatching;
#[cfg(feature = "harness")]
pub mod harness;
mod mark;
mod navigation;
mod run;
mod presentation;
mod question_watch;
mod slots;
mod winui;

pub use guinea_app::feature::{FeatureInitContext, Install};
pub use guinea_core::guard::{Ask, Verdict};
pub use guinea_macros::{Routable, winui_layout as layout, winui_page as page};
pub use guinea_router::navigator::{Moved, Navigator, Routable};
pub use mark::MarkExt;
pub use navigation::NavigatorExt;
pub use run::{MAIN, NativeWindow, Window, WindowContextExt, run, show_window, window};
pub use winui::*;

/// The windows-reactor this backend uses. Applications can draw with this
/// re-export to keep their views on the same version of Reactor as Guinea.
pub use windows_reactor as reactor;
