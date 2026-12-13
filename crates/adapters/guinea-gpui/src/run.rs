//! Installing the application into gpui's loop, and opening its windows.

use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt as _;
use gpui::{
    AnyView, App, AsyncApp, Context, PromptButton, PromptLevel, Render, SharedString,
    Subscription, TitlebarOptions, Window as GpuiWindow, WindowHandle, WindowOptions, div,
    prelude::*,
};
use guinea_app::app::roots;
use guinea_app::app::{FeatureBuilder, GuineaHost, Stop, start};
use guinea_app::app::windows;
use guinea_core::scope::Scope;
use guinea_core::ui_thread::UiLoop;
use guinea_router::mount::Pass;
use guinea_router::navigator::{Asking, Navigator, Routable, Watching};

use crate::{GpuiDraws, Mountable, Refresher, drawn};

/// What [`run`] calls the window it opens.
pub const MAIN: &str = "main";

/// A window: the layout it roots at, where it starts, and how gpui opens it.
///
/// ```
/// # use guinea_gpui::{Layout, LayoutCx, Routable, Window, gpui, layout};
/// # use gpui::IntoElement;
/// # #[derive(Clone, PartialEq, Debug, Routable)]
/// # enum Route {
/// #     Processes,
/// # }
/// # #[derive(Default)]
/// # struct Shell;
/// # #[layout]
/// # impl Layout for Shell {
/// #     fn render(&mut self, _: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement {
/// #         gpui::div()
/// #     }
/// # }
/// # let _window =
/// Window::of::<Shell>().title("guinea").at(Route::Processes)
/// # ;
/// ```
pub struct Window {
    title: SharedString,
    options: WindowOptions,
    pub(crate) root: Root,
    pub(crate) start: Option<Box<dyn FnOnce(Scope) -> Rc<dyn Asking>>>,
}

/// The layout a window roots at.
pub(crate) struct Root {
    mount: fn(&mut App, Scope) -> anyhow::Result<AnyView>,
}

impl Root {
    pub(crate) fn of<L: Mountable<Params = ()>>() -> Self {
        Self {
            mount: |gpui, window| {
                let pass = Pass::begin(window);
                let mounted = pass.mount::<L, ()>(&(), |cx| L::install(gpui, cx, &()));
                pass.end();
                mounted.map(drawn)
            },
        }
    }
}

impl Window {
    /// A window whose content is the layout or page `L`.
    pub fn of<L: Mountable<Params = ()>>() -> Self {
        Self {
            title: SharedString::default(),
            options: WindowOptions::default(),
            root: Root::of::<L>(),
            start: None,
        }
    }

    /// Starts the window at `route`, with a navigator of its own over `R`:
    /// what the layouts in it find with `cx.navigate::<R>()`, and whose
    /// guards' questions the window asks with gpui's native prompt.
    pub fn at<R: Routable>(mut self, route: R) -> Self {
        self.start = Some(Box::new(move |window| Rc::new(Navigator::open(window, route)) as Rc<dyn Asking>));
        self
    }

    /// Sets the window's titlebar title.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    /// How gpui opens the window: its bounds, decorations, kind.
    pub fn options(mut self, options: WindowOptions) -> Self {
        self.options = options;
        self
    }

    fn gpui_options(self) -> (WindowOptions, Root, Option<Box<dyn FnOnce(Scope) -> Rc<dyn Asking>>>) {
        let mut options = self.options;
        options.titlebar = Some(TitlebarOptions {
            title: (!self.title.is_empty()).then_some(self.title),
            ..options.titlebar.unwrap_or_default()
        });
        (options, self.root, self.start)
    }
}

/// Opens another window of a running application, from a gpui context.
///
/// ```
/// # use guinea_gpui::{Layout, LayoutCx, Window, gpui, layout, window};
/// # use gpui::IntoElement;
/// # #[derive(Default)]
/// # struct Inspector;
/// # #[layout]
/// # impl Layout for Inspector {
/// #     fn render(&mut self, _: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement {
/// #         gpui::div()
/// #     }
/// # }
/// # fn open(cx: &mut gpui::App) {
/// window(Window::of::<Inspector>().title("Inspector")).open(cx);
/// # }
/// ```
pub fn window(window: Window) -> NewWindow {
    NewWindow(window)
}

/// A window waiting to be opened in the running gpui application.
pub struct NewWindow(Window);

impl NewWindow {
    /// Opens it under the running application.
    pub fn open(self, cx: &mut App) {
        let (options, root, start) = self.0.gpui_options();
        let Some(installed) = cx.try_global::<InstalledGlobal>().map(|global| global.0.clone()) else {
            tracing::error!("guinea-gpui: no running application to open a window in");
            return;
        };
        open_shell_window(cx, options, root, start, installed);
    }
}

struct Installed {
    _host: GuineaHost,
}

#[derive(Clone)]
struct InstalledGlobal(Rc<Installed>);

impl gpui::Global for InstalledGlobal {}

struct RootShell {
    content: AnyView,
    asking: Option<(Rc<dyn Asking>, Watching)>,
    prompting: bool,
    _installed: Rc<Installed>,
    _root: roots::Root,
    _visibility: Subscription,
    _closed: Subscription,
}

impl RootShell {
    fn ask(&mut self, window: &mut GpuiWindow, cx: &mut Context<Self>) {
        let Some((asking, _)) = &self.asking else {
            return;
        };
        let Some(ask) = asking.pending() else {
            return;
        };
        if self.prompting {
            return;
        }

        self.prompting = true;
        let asking = asking.clone();
        let weak = cx.weak_entity();
        let answers = [
            PromptButton::Cancel(ask.cancel.into()),
            PromptButton::Ok(ask.confirm.into()),
        ];
        let choice = window.prompt(PromptLevel::Warning, &ask.text, None, &answers, cx);
        cx.spawn(async move |_this, cx: &mut AsyncApp| {
            if let Ok(index) = choice.await {
                asking.answer(index == 1);
            }
            let _ = weak.update(cx, |this, _| this.prompting = false);
        })
        .detach();
    }
}

impl Render for RootShell {
    fn render(&mut self, window: &mut GpuiWindow, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.ask(window, cx);
        div().size_full().child(self.content.clone())
    }
}

/// Builds the application with `app`, opens the window it returns, and runs
/// until the last window closes.
///
/// ```no_run
/// # use guinea_app::app::FeatureBuilder;
/// # use guinea_gpui::{Layout, LayoutCx, Routable, Window, gpui, layout, run};
/// # use guinea_macros::{feature, installs};
/// # use gpui::IntoElement;
/// # #[derive(Clone, PartialEq, Debug, Routable)]
/// # enum Route {
/// #     Processes,
/// # }
/// # #[derive(Default)]
/// # struct Shell;
/// # #[layout]
/// # impl Layout for Shell {
/// #     fn render(&mut self, _: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement {
/// #         gpui::div()
/// #     }
/// # }
/// # feature! {
/// #     Activity {}
/// # }
/// # #[installs]
/// # fn activity(_app: &mut FeatureBuilder) -> anyhow::Result<Activity> {
/// #     Ok(Activity)
/// # }
/// fn app(app: &mut FeatureBuilder) -> anyhow::Result<Window> {
///     app.install::<Activity>()?;
///     Ok(Window::of::<Shell>().title("guinea").at(Route::Processes))
/// }
///
/// # fn main() -> anyhow::Result<()> {
/// run(app)
/// # }
/// ```
///
/// A root that fails to mount ends it with why, before the window opens.
pub fn run(app: impl FnOnce(&mut FeatureBuilder) -> anyhow::Result<Window> + 'static) -> anyhow::Result<()> {
    let failure = Rc::new(RefCell::new(None));
    let reported = failure.clone();
    let mut startup = Some(app);

    gpui_platform::application().run(move |cx: &mut App| {
        let (wake_tx, mut wake_rx) = futures::channel::mpsc::unbounded::<()>();
        let ui = UiLoop::install_waking(move || {
            let _ = wake_tx.unbounded_send(());
        });
        cx.spawn(async move |_cx: &mut AsyncApp| {
            while wake_rx.next().await.is_some() {
                ui.drain();
            }
        })
        .detach();

        let app = startup.take().expect("application starts once");
        let (host, window) = match start("gpui", app) {
            Ok(started) => started,
            Err(error) if error.is::<Stop>() => {
                cx.quit();
                return;
            }
            Err(error) => {
                *reported.borrow_mut() = Some(error.context("guinea: installing the application"));
                cx.quit();
                return;
            }
        };

        let installed = Rc::new(Installed { _host: host });
        cx.set_global(InstalledGlobal(installed.clone()));

        let (options, root, start) = window.gpui_options();
        match mount_shell(cx, root, start, installed.clone()) {
            Ok((scope, main, content, asking)) => {
                let opened = open_window(cx, options, content, asking, scope, main, installed);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    if let Err(error) = opened.await {
                        *reported.borrow_mut() = Some(error);
                        cx.update(|cx| cx.quit());
                    }
                })
                .detach();
            }
            Err(error) => {
                *reported.borrow_mut() = Some(error.context("guinea: mounting the main window"));
                cx.quit();
            }
        }
    });

    if let Some(error) = failure.borrow_mut().take() {
        return Err(error);
    }
    Ok(())
}

type MountedShell = (
    Scope,
    roots::Root,
    AnyView,
    Option<Rc<dyn Asking>>,
);

fn mount_shell(
    cx: &mut App,
    root: Root,
    start: Option<Box<dyn FnOnce(Scope) -> Rc<dyn Asking>>>,
    installed: Rc<Installed>,
) -> anyhow::Result<MountedShell> {
    let main = roots::Root::under(&installed._host.context());
    let scope = main.scope();
    roots::set_label(scope, MAIN);
    scope.drawn_by(GpuiDraws);

    let asking = start.map(|start| start(scope));
    let content = (root.mount)(cx, scope)?;
    Ok((scope, main, content, asking))
}

fn open_shell_window(
    cx: &mut App,
    options: WindowOptions,
    root: Root,
    start: Option<Box<dyn FnOnce(Scope) -> Rc<dyn Asking>>>,
    installed: Rc<Installed>,
) {
    match mount_shell(cx, root, start, installed.clone()) {
        Ok((scope, main, content, asking)) => {
            open_window(cx, options, content, asking, scope, main, installed).detach_and_log_err(cx);
        }
        Err(error) => {
            tracing::error!("guinea-gpui: mounting the window failed: {error:#}");
        }
    }
}

fn open_window(
    cx: &mut App,
    options: WindowOptions,
    content: AnyView,
    asking: Option<Rc<dyn Asking>>,
    scope: Scope,
    main: roots::Root,
    installed: Rc<Installed>,
) -> gpui::Task<anyhow::Result<WindowHandle<RootShell>>> {
    cx.open_window(options, move |window, cx| {
        let closed = cx.on_window_closed(move |_cx, _id| {});

        cx.new(|cx| {
            let visibility = cx.observe_window_visibility(window, move |_this, visibility, _window, _cx| {
                windows::set_presentation(scope, visibility.is_visible(), false);
            });
            let asking = asking.map(|asking| {
                let refresher = Refresher::of(cx);
                let watch = asking.watch(Box::new(move || refresher.refresh()));
                (asking, watch)
            });
            RootShell {
                content,
                asking,
                prompting: false,
                _installed: installed,
                _root: main,
                _visibility: visibility,
                _closed: closed,
            }
        })
    })
}
