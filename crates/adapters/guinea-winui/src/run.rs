//! Opening windows, and taking the application apart once the last one closes.

use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::rc::Rc;

use guinea_app::app::roots;
use guinea_app::app::{AppContext, FeatureBuilder, GuineaHost, Stop, start};
use guinea_app::feature::ScopeContext;
use guinea_core::scope::Scope;
use guinea_router::mount::{Pass, Reads};
use guinea_router::navigator::{Asking, Navigator, Routable, Watching};
use windows_reactor::{
    Callback, LocalSender, Component, ComponentContext, ContentDialog, ContentDialogExt,
    ContentDialogResult, Grid, TextBlock, View, ViewContext, WindowVisuals,
};

use crate::winui::{Layout, LayoutCx, Mountable, NewWindow, Page, PageCx, Shown};

/// The label this backend gives its first window, matching the other four.
pub const MAIN: &str = "main";

thread_local! {
    static PROXY: RefCell<Option<LocalSender<RuntimeMessage>>> = const { RefCell::new(None) };
    static STANDING: Cell<usize> = const { Cell::new(0) };
    static FAILED: RefCell<Option<anyhow::Error>> = const { RefCell::new(None) };
    static WINDOWS: RefCell<Vec<Scope>> = const { RefCell::new(Vec::new()) };
}

/// A window's scope, to be removed before the application is: what it mounted
/// reads from what the application holds. Whether it is the only window
/// standing - the main one.
fn standing(window: Scope) -> bool {
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        windows.retain(|window| window.is_alive());
        windows.push(window);
        windows.len() == 1
    })
}

/// The main window's root did not mount: the application ends, and [`run`]
/// returns `error`.
fn failed(error: anyhow::Error) {
    FAILED.with(|failed| *failed.borrow_mut() = Some(error));

    if let Some(proxy) = PROXY.with(|slot| slot.borrow().clone()) {
        let _ = proxy.send(RuntimeMessage::Exit);
    }
}

/// The application a window belongs to, kept in the window's scope.
struct Application(AppContext);

/// The application the window `from` is in belongs to.
pub(crate) fn application(from: Scope) -> Option<AppContext> {
    std::iter::successors(Some(from), Scope::parent)
        .find_map(|scope| scope.try_kept::<Application, _>(|app| app.0.clone()))
}

/// The Win32 window hosting a Guinea root.
pub struct NativeWindow {
    handle: *mut c_void,
    root: roots::RootId,
}

impl NativeWindow {
    /// Borrows the HWND for a native call on the window's UI thread.
    pub fn as_raw(&self) -> *mut c_void {
        self.handle
    }

    /// The Guinea root hosted in this window.
    pub fn root_id(&self) -> roots::RootId {
        self.root
    }
}

/// Reaches the native window of the current scope.
pub trait WindowContextExt {
    /// Calls `use_window` with the HWND of this scope's root. Reactor supplies it after
    /// its first native show. Guinea installs the window's layout and page after this point.
    /// Returns `None` outside a live native WinUI window, including in recording tests.
    fn with_native_window<R>(&self, use_window: impl FnOnce(&NativeWindow) -> R) -> Option<R>;
}

fn native_window(scope: Scope) -> Option<NativeWindow> {
    std::iter::successors(Some(scope), Scope::parent).find_map(|scope| {
        scope.try_kept::<NativeWindow, _>(|window| NativeWindow {
            handle: window.handle,
            root: window.root,
        })
    })
}

impl WindowContextExt for ScopeContext {
    fn with_native_window<R>(&self, use_window: impl FnOnce(&NativeWindow) -> R) -> Option<R> {
        native_window(self.__scope()).as_ref().map(use_window)
    }
}

impl<P: Page> WindowContextExt for PageCx<'_, '_, P> {
    fn with_native_window<R>(&self, use_window: impl FnOnce(&NativeWindow) -> R) -> Option<R> {
        native_window(self.__scope()).as_ref().map(use_window)
    }
}

impl<L: Layout> WindowContextExt for LayoutCx<'_, '_, L> {
    fn with_native_window<R>(&self, use_window: impl FnOnce(&NativeWindow) -> R) -> Option<R> {
        native_window(self.__scope()).as_ref().map(use_window)
    }
}

/// Another window of the application.
///
/// It gets a navigator of its own, when it starts somewhere; the application
/// is the one it is opened from.
pub fn window(window: Window) -> NewWindow {
    NewWindow::under(move |app| opening(app, window))
}

/// Builds a callback that opens or reactivates a named window of the current application.
///
/// The first declaration for the name supplies its layout and initial route. While the
/// window is open, subsequent calls preserve its scope and navigation. A name remains
/// available to reopen after that window closes.
///
/// # Panics
/// If `window` has no [`Window::named`] key.
pub fn show_window(window: Window) -> Callback<()> {
    show(window, None)
}

pub(crate) fn show(window: Window, owner: Option<Scope>) -> Callback<()> {
    assert!(window.name.is_some(), "show_window requires Window::named");
    let sender = PROXY.with(|proxy| proxy.borrow().clone());
    Callback::new(move |()| {
        if owner.is_some_and(|scope| !scope.is_alive()) {
            return;
        }
        if let Some(sender) = &sender {
            let _ = sender.send(RuntimeMessage::Show(window.clone()));
        }
    })
}

fn opening(app: &AppContext, window: Window) -> View {
    let rooted = Rooted {
        app: app.clone(),
        window,
    };
    View::component::<Chrome>(rooted)
}

/// Builds the application with `app` once XAML is up, opens the window it
/// returns, and runs until the last window closes.
///
/// ```no_run
/// # use guinea_app::app::FeatureBuilder;
/// # use guinea_macros::{feature, installs};
/// # use guinea_winui::reactor::{TextBlock, View};
/// # use guinea_winui::{Layout, LayoutCx, Routable, Window, layout, run};
/// # #[derive(Clone, PartialEq, Debug, Routable)]
/// # enum Route {
/// #     Processes,
/// # }
/// # #[derive(Default)]
/// # struct Shell;
/// # #[layout]
/// # impl Layout for Shell {
/// #     fn view(&self, _cx: &mut LayoutCx<'_, '_, Self>) -> View {
/// #         TextBlock::new().text("guinea").into()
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
pub fn run(app: impl FnOnce(&mut FeatureBuilder) -> anyhow::Result<Window> + 'static) -> anyhow::Result<()> {
    let failure = Rc::new(RefCell::new(None));
    let input = RuntimeInput { app: RefCell::new(Some(Box::new(app))), failure: failure.clone() };
    let result = windows_reactor::App::run_application::<Runtime>(input);

    PROXY.with(|slot| slot.borrow_mut().take());

    if let Some(error) = failure.borrow_mut().take() {
        if error.is::<Stop>() {
            return Ok(());
        }
        return Err(error.context("guinea: installing the application"));
    }
    if let Some(error) = FAILED.with(|failed| failed.borrow_mut().take()) {
        return Err(error.context("guinea: mounting the main window"));
    }
    result.map_err(|error| anyhow::anyhow!("windows-reactor: {error}"))
}

type Startup = Box<dyn FnOnce(&mut FeatureBuilder) -> anyhow::Result<Window>>;

struct RuntimeInput {
    app: RefCell<Option<Startup>>,
    failure: Rc<RefCell<Option<anyhow::Error>>>,
}

struct Runtime {
    windows: BTreeMap<String, View>,
    installed: Option<Installed>,
}

enum RuntimeMessage {
    Show(Window),
    Exit,
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires WinUI initialization; exits before creating a window"]
    fn startup_failure_is_returned_without_opening_a_window() {
        let error = super::run(|_| Err(anyhow::anyhow!("startup fixture failure")))
            .expect_err("startup must fail");
        assert_eq!(error.root_cause().to_string(), "startup fixture failure");
    }
}

impl windows_reactor::Application for Runtime {
    type Input = RuntimeInput;
    type Message = RuntimeMessage;

    fn create(input: &RuntimeInput, cx: &windows_reactor::ApplicationContext<Self>) -> Self {
        PROXY.with(|slot| *slot.borrow_mut() = Some(cx.sender()));
        let result = (|| {
            crate::dispatching::install()?;
            let app = input.app.borrow_mut().take().expect("application starts once");
            let (host, window) = start("winui", app)?;
            let name = window.name.clone().unwrap_or_else(|| MAIN.to_owned());
            let view = opening(&host.context(), window);
            Ok::<_, anyhow::Error>((name, view, Installed { host }))
        })();
        match result {
            Ok((name, window, installed)) => {
                cx.show_window(name.clone());
                Self { windows: BTreeMap::from([(name, window)]), installed: Some(installed) }
            }
            Err(error) => {
                *input.failure.borrow_mut() = Some(error);
                cx.exit();
                Self { windows: BTreeMap::new(), installed: None }
            }
        }
    }

    fn update(&mut self, message: RuntimeMessage, cx: &windows_reactor::ApplicationContext<Self>) {
        match message {
            RuntimeMessage::Show(window) => {
                let Some(installed) = &self.installed else { return; };
                let name = window.name.clone().expect("named window");
                self.windows.entry(name.clone()).or_insert_with(|| opening(&installed.host.context(), window));
                cx.show_window(name);
            }
            RuntimeMessage::Exit => cx.exit(),
        }
    }

    fn view(&self, _: &RuntimeInput, _: &windows_reactor::ApplicationViewContext<Self>) -> windows_reactor::ApplicationView {
        self.windows.iter().fold(windows_reactor::ApplicationView::new(), |app, (name, view)| {
            app.window::<Shown>(name.as_str(), view.clone())
        })
    }
}

/// The application, torn down when the reactor lets go of it - what the
/// windows mounted first, which the reactor would otherwise take down after
/// it.
struct Installed {
    host: GuineaHost,
}

impl Drop for Installed {
    fn drop(&mut self) {
        let windows = WINDOWS.with(|windows| std::mem::take(&mut *windows.borrow_mut()));
        for window in windows.into_iter().filter(|window| window.is_alive()) {
            window.remove();
        }
    }
}

/// A window: the layout it roots at, where it starts, and how it looks.
///
/// ```
/// # use guinea_winui::reactor::{TextBlock, View};
/// # use guinea_winui::{Layout, LayoutCx, Routable, Window, layout};
/// # #[derive(Clone, PartialEq, Debug, Routable)]
/// # enum Route {
/// #     Processes,
/// # }
/// # #[derive(Default)]
/// # struct Shell;
/// # #[layout]
/// # impl Layout for Shell {
/// #     fn view(&self, _cx: &mut LayoutCx<'_, '_, Self>) -> View {
/// #         TextBlock::new().text("guinea").into()
/// #     }
/// # }
/// # let _window =
/// Window::of::<Shell>().title("guinea").at(Route::Processes)
/// # ;
/// ```
#[derive(Clone)]
pub struct Window {
    name: Option<String>,
    title: String,
    visuals: Option<WindowVisuals>,
    root: Root,
    start: Option<Rc<dyn Fn(Scope) -> Rc<dyn Asking>>>,
}

/// The layout a window roots at, by type.
#[derive(Clone, Copy)]
struct Root {
    kind: TypeId,
    mount: fn(&Pass) -> anyhow::Result<Scope>,
    name: &'static str,
}

impl Window {
    /// A window whose content is the layout or page `L`.
    pub fn of<L: Mountable<Params = ()>>() -> Self {
        Self {
            name: None,
            title: String::new(),
            visuals: None,
            root: Root {
                kind: TypeId::of::<L>(),
                mount: |pass| pass.mount::<L, ()>(&(), |cx| L::install(cx, &())),
                name: std::any::type_name::<L>(),
            },
            start: None,
        }
    }

    /// Starts the window at `route`, with a navigator of its own over `R`:
    /// what the layouts in it find with `cx.navigate::<R>()`, and whose
    /// guards' questions the window puts up as a dialog.
    pub fn at<R: Routable>(mut self, route: R) -> Self {
        self.start = Some(Rc::new(move |window| {
            let navigator = Navigator::open(window, route.clone());

            #[cfg(feature = "harness")]
            crate::harness::remember_window(window, &navigator);

            Rc::new(navigator) as Rc<dyn Asking>
        }));
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Names this window's root and gives [`show_window`] its application key.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn client_size(mut self, width: f64, height: f64) -> Self {
        self.visuals = Some(self.visuals.take().unwrap_or_default().client_size(width, height));
        self
    }

    /// Supplies the native Reactor window's visual configuration.
    pub fn visuals(mut self, visuals: WindowVisuals) -> Self {
        self.visuals = Some(visuals);
        self
    }
}

/// The same title, size and root, starting the same way.
impl PartialEq for Window {
    fn eq(&self, other: &Self) -> bool {
        let start = match (&self.start, &other.start) {
            (Some(mine), Some(theirs)) => Rc::ptr_eq(mine, theirs),
            (None, None) => true,
            _ => false,
        };
        self.name == other.name && self.title == other.title && self.visuals == other.visuals && self.root.kind == other.root.kind && start
    }
}

/// What a window is opened with: the application whose window it is, and
/// the window.
#[derive(Clone)]
pub(crate) struct Rooted {
    pub(crate) app: AppContext,
    pub(crate) window: Window,
}

/// The same application, the same window.
impl PartialEq for Rooted {
    fn eq(&self, other: &Self) -> bool {
        self.app == other.app && self.window == other.window
    }
}

/// A window's root: its chrome, its navigator, and the layout it roots at.
///
/// It owns the window's scope, under the application's, which is what makes
/// a window a root: the root opens it when the component is created and
/// closes it when the component is dropped.
pub(crate) struct Chrome {
    root: roots::Root,
    asking: Option<(Rc<dyn Asking>, Watching)>,
    main: bool,
    native_ready: bool,
    _panel: guinea_core::observability::panels::PanelGuard,
}

/// A guard's question came or went, or the navigator moved.
pub(crate) enum Heard { Navigation, WindowReady }

impl Component for Chrome {
    type Input = Rooted;
    type Message = Heard;

    fn create(input: &Rooted, cx: &ComponentContext<Self>) -> Self {
        STANDING.with(|standing| standing.set(standing.get() + 1));

        let root = roots::Root::under(&input.app);
        let window = root.scope();
        window.drawn_by(crate::winui::Reactor);
        window.keep(Application(input.app.clone()));
        let main = standing(window);
        if let Some(label) = input.window.name.as_deref().or(main.then_some(MAIN)) {
            roots::set_label(window, label);
        }

        let root_id = root.id();
        let queued = cx.run_window(move |native| {
            if !window.is_alive() { return Heard::WindowReady; }
            let handle = native.as_raw();
            if handle.is_null() { return Heard::WindowReady; }
            window.keep(NativeWindow { handle, root: root_id });
            match crate::presentation::Observation::install(handle, window) {
                Ok(observation) => window.keep(observation),
                Err(error) => tracing::warn!(%error, "observing window presentation"),
            }
            Heard::WindowReady
        });

        let asking = input.window.start.as_ref().map(|start| {
            let navigator = start(window);
            let sender = cx.sender();
            let watching = crate::question_watch::watch_questions(&navigator, move || {
                let _gone = !sender.send(Heard::Navigation);
            });
            (navigator, watching)
        });

        Self {
            _panel: crate::devtools::offer(root.id().get(), window),
            root,
            main,
            native_ready: !queued,
            asking,
        }
    }

    fn update(&mut self, heard: Heard, _cx: &ComponentContext<Self>) {
        if matches!(heard, Heard::WindowReady) { self.native_ready = true; }
    }

    fn view(&self, input: &Rooted, cx: &mut ViewContext<Self>) -> View {
        let _caused = crate::winui::caused(cx);
        let window = &input.window;

        cx.window_title(window.title.clone());
        if let Some(visuals) = &window.visuals {
            cx.window_visuals(visuals.clone());
        }

        if !self.native_ready { return Grid::new().into(); }

        let scope = self.root.scope();
        let pass = Pass::begin(scope);
        let mounted = (window.root.mount)(&pass);
        pass.end();

        let content: View = match mounted {
            Ok(root) => crate::winui::drawn(root),
            Err(error) => {
                let shown = format!("{error:#}");
                tracing::error!(error = %shown, root = window.root.name, "the window's root did not mount");
                if self.main {
                    failed(error);
                }
                TextBlock::new().text(shown).into()
            }
        };

        let grid = Grid::new().children((content,));
        match &self.asking {
            Some((navigator, _)) => grid.content_dialog(question(navigator)),
            None => grid.into(),
        }
    }
}

impl Drop for Chrome {
    fn drop(&mut self) {
        let last = STANDING.with(|standing| {
            let left = standing.get().saturating_sub(1);
            standing.set(left);
            left == 0
        });

        if last && let Some(proxy) = PROXY.with(|slot| slot.borrow().clone()) {
            let _ = proxy.send(RuntimeMessage::Exit);
        }
    }
}

/// The question a guard is waiting on, as a dialog whose buttons answer it.
///
/// Always attached to the root and shown only while there is a question, so
/// what the window mounted keeps its place whether one is asked or not.
fn question(navigator: &Rc<dyn Asking>) -> ContentDialog {
    let pending = navigator.pending();
    let open = pending.is_some();
    let ask = pending.unwrap_or_else(|| guinea_core::guard::Ask::new("", "", ""));

    let answering = navigator.clone();
    ContentDialog::new()
        .is_open(open)
        .primary_button_text(ask.confirm)
        .close_button_text(ask.cancel)
        .on_closed(move |result: ContentDialogResult| {
            answering.answer(result == ContentDialogResult::Primary);
        })
        .content(TextBlock::new().text(ask.text))
}
