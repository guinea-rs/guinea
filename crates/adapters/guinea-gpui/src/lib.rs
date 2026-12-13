//! guinea on gpui: scoped features, reducers and routing inside gpui's own
//! entity tree.
//!
//! Unlike the Elm backends, there is no message enum and no `update` step
//! here. A page or a layout renders directly into gpui's [`IntoElement`] and
//! changes its own state in gpui's callbacks - `cx.listener`, actions,
//! `EventEmitter`. What [`PageCx`] and [`LayoutCx`] add is the application
//! around that view: `cx.read::<Board>()` reads a reducer in scope and
//! notifies this entity when it changes, `cx.navigate::<Route>()` finds the
//! window's navigator, and `cx.mount` / `cx.outlet` mount child views into
//! scopes of their own.

extern crate self as guinea_gpui;

mod run;

#[cfg(test)]
mod tests;

pub use gpui;
pub use gpui_platform;

pub use guinea_app::feature::{FeatureInitContext, Install};
pub use guinea_core::guard::{Ask, Verdict};
pub use guinea_macros::{Routable, gpui_layout as layout, gpui_page as page};
pub use guinea_router::navigator::{Moved, Navigator, Routable};
pub use run::{MAIN, Window, run, window};

/// What a gpui page or layout written with guinea imports: gpui's own
/// prelude beside the traits and contexts a view is written with.
pub mod prelude {
    pub use gpui::prelude::*;
    pub use guinea_app::feature::{FeatureInitContext, Install};
    pub use guinea_macros::{Routable, gpui_layout as layout, gpui_page as page};
    pub use guinea_router::navigator::{Navigator, Routable};

    pub use crate::{Child, Layout, LayoutCx, Mount, Page, PageCx, Window, mount, run, window};
}

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext, AsyncApp, Context, Entity, EntityId, Global, IntoElement,
    SharedString, WeakEntity, Window as GpuiWindow, div, prelude::*,
};
use guinea_core::__private::ReducerBinding;
use guinea_core::actor::shape::Declared;
use guinea_core::feature::Dispatch;
use guinea_core::observability::Rendering;
use guinea_core::scope::{Reducer, Scope};
use guinea_router::mount::{Outlet, Pass, Reads, binding, navigator};
use guinea_router::navigator::Watching;

/// A leaf: what a layout mounts, and its own state.
///
/// Drawing is native gpui: [`Page::render`] returns an [`IntoElement`], with
/// no wrapper around gpui's elements. State a feature owns is read with
/// [`PageCx::read`]; the page's own UI state is changed in callbacks made
/// with [`PageCx::listener`], which notify the view afterwards.
///
/// ```ignore
/// #[page]
/// impl Page for Summary {
///     fn render(&mut self, cx: &mut PageCx<'_, '_, Self>) -> impl IntoElement {
///         let (board, actions) = cx.read::<Board>();
///         div()
///             .child(board.0.summary())
///             .child(
///                 div()
///                     .id("undo")
///                     .on_click(cx.listener(move |_, _, cx| {
///                         cx.read::<Board>().1.emit(Undo);
///                     })),
///             )
///     }
/// }
/// ```
///
/// `#[page]` writes what is left out: `Params` as `()`, and the `install`
/// that starts from `Default`.
pub trait Page: Sized + 'static {
    /// Where `impl Page` was written, for devtools to link to.
    const DECLARED: Option<Declared> = None;

    /// What the page is mounted with: `cx.mount::<ProcessPage>(&pid)`.
    type Params: PartialEq + Clone + 'static;

    /// Mounts the page: installs what it needs while it is mounted, and
    /// returns the state it starts with. Runs once per scope, when the scope
    /// is made.
    fn install(cx: &Install<Self::Params>) -> anyhow::Result<Self>;

    /// Builds the page's gpui element tree, and subscribes it to what it
    /// reads through `cx`.
    fn render(&mut self, cx: &mut PageCx<'_, '_, Self>) -> impl IntoElement;
}

/// A branch: builds its own chrome and mounts what goes under it with
/// [`LayoutCx::mount`] and [`LayoutCx::outlet`].
pub trait Layout: Sized + 'static {
    /// Where `impl Layout` was written; see [`Page::DECLARED`].
    const DECLARED: Option<Declared> = None;

    /// What the layout is mounted with, as a page is: see [`Page::Params`].
    type Params: PartialEq + Clone + 'static;

    /// See [`Page::install`].
    fn install(cx: &Install<Self::Params>) -> anyhow::Result<Self>;

    /// Builds the layout's gpui element tree, mounting its children.
    fn render(&mut self, cx: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement;
}

/// A page or a layout: what [`LayoutCx::mount`] mounts. `#[page]` and
/// `#[layout]` write it.
#[doc(hidden)]
pub trait Mountable: 'static {
    type Params: PartialEq + Clone + 'static;

    fn install(
        gpui: &mut App,
        cx: &FeatureInitContext,
        params: &Self::Params,
    ) -> anyhow::Result<()>;
}

#[doc(hidden)]
pub fn install_page<P: Page>(
    gpui: &mut App,
    cx: &FeatureInitContext,
    params: &P::Params,
) -> anyhow::Result<()> {
    let scope = cx.__scope();
    guinea_router::mount::written(scope, P::DECLARED);
    let page = P::install(&Install::new(cx, params))?;
    attach(gpui, scope, PageNode { scope, page });
    Ok(())
}

#[doc(hidden)]
pub fn install_layout<L: Layout>(
    gpui: &mut App,
    cx: &FeatureInitContext,
    params: &L::Params,
) -> anyhow::Result<()> {
    let scope = cx.__scope();
    guinea_router::mount::written(scope, L::DECLARED);
    let layout = L::install(&Install::new(cx, params))?;
    attach(gpui, scope, LayoutNode { scope, layout });
    Ok(())
}

fn attach<T: gpui::Render>(gpui: &mut App, scope: Scope, state: T) -> Entity<T> {
    let entity = gpui.new(|_| state);
    gpui.update_default_global::<Scopes, _>(|scopes, _| {
        scopes.0.retain(|_, scope| scope.is_alive());
        scopes.0.insert(entity.entity_id(), scope);
    });
    scope.keep(AnyView::from(entity.clone()));
    scope.keep(entity.clone());
    entity
}

#[derive(Default)]
struct Scopes(HashMap<EntityId, Scope>);

impl Global for Scopes {}

/// The gpui entity behind a mounted [`Page`].
///
/// Named in public only so [`PageCx::raw`] can hand out gpui's own
/// `Context`; an application never names it.
#[doc(hidden)]
pub struct PageNode<P: Page> {
    scope: Scope,
    page: P,
}

/// The gpui entity behind a mounted [`Layout`]; see [`PageNode`].
#[doc(hidden)]
pub struct LayoutNode<L: Layout> {
    scope: Scope,
    layout: L,
}

impl<P: Page> gpui::Render for PageNode<P> {
    fn render(&mut self, window: &mut GpuiWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let _drawing = Rendering::of(std::any::type_name::<P>());
        let mut cx = PageCx {
            window,
            cx,
            scope: self.scope,
            page: PhantomData,
        };
        self.page.render(&mut cx).into_any_element()
    }
}

impl<L: Layout> gpui::Render for LayoutNode<L> {
    fn render(&mut self, window: &mut GpuiWindow, cx: &mut Context<Self>) -> impl IntoElement {
        let _drawing = Rendering::of(std::any::type_name::<L>());
        let mut cx = LayoutCx {
            window,
            cx,
            scope: self.scope,
            layout: PhantomData,
        };
        self.layout.render(&mut cx).into_any_element()
    }
}

/// What a page's drawing is handed: gpui's window, the scope's features and
/// the navigator.
pub struct PageCx<'a, 'cx: 'a, P: Page> {
    window: &'a mut GpuiWindow,
    cx: &'a mut Context<'cx, PageNode<P>>,
    scope: Scope,
    page: PhantomData<fn() -> P>,
}

impl<'cx, P: Page> PageCx<'_, 'cx, P> {
    /// Reads a reducer in scope, and draws this page again when it moves.
    ///
    /// The state comes shared, not copied: reading it costs a reference
    /// count, and a change made while it is held goes to a copy.
    pub fn read<R>(&mut self) -> (Rc<R>, Dispatch)
    where
        R: Reducer + PartialEq,
    {
        use_reducer(self.scope, self.cx)
    }

    /// The reducer's binding: its state, and a push straight into it, for
    /// state the UI owns outright. State a feature drives is asked through
    /// [`PageCx::read`]'s dispatch instead.
    pub fn binding<R: Reducer>(&self) -> ReducerBinding<R> {
        binding::<R>(self.scope)
    }

    /// What may be asked of the feature that owns `R`, without drawing this
    /// page again when `R` moves.
    pub fn dispatch<R: Reducer>(&self) -> Dispatch {
        binding::<R>(self.scope).dispatch()
    }

    /// The navigator over `R` nearest above this page, drawing it again when
    /// the navigator moves or a guard's question comes or goes.
    pub fn navigate<R: Routable>(&mut self) -> Navigator<R> {
        watch_navigator(self.scope, self.cx)
    }

    /// A gpui event callback that changes this page's own state, then
    /// notifies the entity so gpui draws it again.
    pub fn listener<E: ?Sized>(
        &self,
        f: impl Fn(&mut P, &E, &mut PageCx<'_, '_, P>) + 'static,
    ) -> impl Fn(&E, &mut GpuiWindow, &mut App) + 'static {
        let scope = self.scope;
        let weak = self.cx.weak_entity();
        move |event, window, app| {
            let _ = weak.update(app, |node, cx| {
                let mut cx = PageCx {
                    window,
                    cx,
                    scope,
                    page: PhantomData,
                };
                f(&mut node.page, event, &mut cx);
            });
        }
    }

    /// The window this page is drawn in.
    pub fn window(&mut self) -> &mut GpuiWindow {
        self.window
    }

    /// Asks gpui to draw this page again.
    pub fn notify(&mut self) {
        self.cx.notify();
    }

    /// gpui's own context of the page's entity, for focus handles, actions
    /// and tasks.
    pub fn raw(&mut self) -> &mut Context<'cx, PageNode<P>> {
        self.cx
    }
}

impl<P: Page> Reads for PageCx<'_, '_, P> {
    fn __scope(&self) -> Scope {
        self.scope
    }

    fn read<R>(&mut self) -> (Rc<R>, Dispatch)
    where
        R: Reducer + PartialEq,
    {
        PageCx::read::<R>(self)
    }
}

/// What a layout's drawing is handed: the same as a page's, and mounting.
pub struct LayoutCx<'a, 'cx: 'a, L: Layout> {
    window: &'a mut GpuiWindow,
    cx: &'a mut Context<'cx, LayoutNode<L>>,
    scope: Scope,
    layout: PhantomData<fn() -> L>,
}

impl<'cx, L: Layout> LayoutCx<'_, 'cx, L> {
    /// See [`PageCx::read`].
    pub fn read<R>(&mut self) -> (Rc<R>, Dispatch)
    where
        R: Reducer + PartialEq,
    {
        use_reducer(self.scope, self.cx)
    }

    /// See [`PageCx::binding`].
    pub fn binding<R: Reducer>(&self) -> ReducerBinding<R> {
        binding::<R>(self.scope)
    }

    /// See [`PageCx::dispatch`].
    pub fn dispatch<R: Reducer>(&self) -> Dispatch {
        binding::<R>(self.scope).dispatch()
    }

    /// See [`PageCx::navigate`].
    pub fn navigate<R: Routable>(&mut self) -> Navigator<R> {
        watch_navigator(self.scope, self.cx)
    }

    /// Mounts `S` - a page or a layout - under this layout, with `params`.
    ///
    /// The same `S` with equal params is the same child in the same scope;
    /// one this layout stops asking for goes at the end of the update,
    /// unless it was [`keep`](Child::keep)s.
    pub fn mount<S: Mountable>(&mut self, params: &S::Params) -> Child {
        let pass = current_pass(self.scope, self.cx);
        let mounted = pass.mount::<S, _>(params, |cx| S::install(self.cx, cx, params));
        let view = match &mounted {
            Ok(scope) => drawn(*scope),
            Err(error) => failed(self.cx, anyhow::anyhow!("{error:#}")),
        };
        Child { pass, mounted, view }
    }

    /// What the nearest navigator over `R` says is here, mounted by `mount`:
    /// the layout's `match` on its own level of the route.
    ///
    /// ```
    /// # use guinea_gpui::prelude::*;
    /// # use gpui::div;
    /// # #[derive(Clone, PartialEq, Debug, Routable)]
    /// # enum Place { Counter, About }
    /// # #[derive(Default)]
    /// # struct CounterPage;
    /// # #[page]
    /// # impl Page for CounterPage {
    /// #     fn render(&mut self, _: &mut PageCx<'_, '_, Self>) -> impl IntoElement { div() }
    /// # }
    /// # #[derive(Default)]
    /// # struct About;
    /// # #[page]
    /// # impl Page for About {
    /// #     fn render(&mut self, _: &mut PageCx<'_, '_, Self>) -> impl IntoElement { div() }
    /// # }
    /// # #[derive(Default)]
    /// # struct Shell;
    /// # #[layout]
    /// # impl Layout for Shell {
    /// #     fn render(&mut self, cx: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement {
    /// let content = cx.outlet::<Place>(|place| match place {
    ///     Place::Counter => mount::<CounterPage>(()).keep(),
    ///     Place::About => mount::<About>(()),
    /// });
    /// # div().child(content)
    /// #     }
    /// # }
    /// ```
    pub fn outlet<R: Routable>(
        &mut self,
        draw: impl FnOnce(&R) -> Mount,
    ) -> AnyView {
        let nav = self.navigate::<R>();
        let pass = current_pass(self.scope, self.cx);
        let gpui = &mut *self.cx;
        match pass.outlet(&nav, |here| draw(here).install(gpui, &pass)) {
            Outlet::Here(scope) | Outlet::Held(scope) => drawn(scope),
            Outlet::Failed(error) => failed(self.cx, error),
            Outlet::Nowhere => blank(self.cx),
        }
    }

    /// See [`PageCx::listener`].
    pub fn listener<E: ?Sized>(
        &self,
        f: impl Fn(&mut L, &E, &mut LayoutCx<'_, '_, L>) + 'static,
    ) -> impl Fn(&E, &mut GpuiWindow, &mut App) + 'static {
        let scope = self.scope;
        let weak = self.cx.weak_entity();
        move |event, window, app| {
            let _ = weak.update(app, |node, cx| {
                let mut cx = LayoutCx {
                    window,
                    cx,
                    scope,
                    layout: PhantomData,
                };
                f(&mut node.layout, event, &mut cx);
            });
        }
    }

    /// See [`PageCx::window`].
    pub fn window(&mut self) -> &mut GpuiWindow {
        self.window
    }

    /// See [`PageCx::notify`].
    pub fn notify(&mut self) {
        self.cx.notify();
    }

    /// See [`PageCx::raw`].
    pub fn raw(&mut self) -> &mut Context<'cx, LayoutNode<L>> {
        self.cx
    }
}

impl<L: Layout> Reads for LayoutCx<'_, '_, L> {
    fn __scope(&self) -> Scope {
        self.scope
    }

    fn read<R>(&mut self) -> (Rc<R>, Dispatch)
    where
        R: Reducer + PartialEq,
    {
        LayoutCx::read::<R>(self)
    }
}

fn use_reducer<R: Reducer + PartialEq, T: 'static>(
    scope: Scope,
    cx: &mut Context<'_, T>,
) -> (Rc<R>, Dispatch) {
    let binding = binding::<R>(scope);
    if !scope.keeps::<WatchedReducers>() {
        scope.keep(WatchedReducers::default());
    }
    let kind = TypeId::of::<R>();
    let first = scope
        .kept::<WatchedReducers, _>(|watched| watched.0.insert(kind))
        .unwrap_or(false);
    if first {
        let refresher = Refresher::of(cx);
        scope.hold_watching(binding.read_by(refresher));
    }
    (binding.get(), binding.dispatch())
}

#[derive(Default)]
struct WatchedReducers(HashSet<TypeId>);

struct WatchedNavs(Vec<(TypeId, Watching)>);

fn watch_navigator<R: Routable, T: 'static>(
    scope: Scope,
    cx: &mut Context<'_, T>,
) -> Navigator<R> {
    let nav = navigator::<R>(scope);
    if !scope.keeps::<WatchedNavs>() {
        scope.keep(WatchedNavs(Vec::new()));
    }
    let kind = TypeId::of::<R>();
    let watched = scope
        .kept::<WatchedNavs, _>(|watched| watched.0.iter().any(|(id, _)| *id == kind))
        .unwrap_or(false);
    if !watched {
        let refresher = Refresher::of(cx);
        let watching = nav.watch(Box::new(move || refresher.refresh()));
        scope.kept::<WatchedNavs, _>(|watched| watched.0.push((kind, watching)));
    }
    nav
}

struct CurrentPass(RefCell<Option<Pass>>);

fn current_pass<T: 'static>(scope: Scope, cx: &mut Context<'_, T>) -> Pass {
    let active = scope
        .try_kept::<CurrentPass, _>(|slot| slot.0.borrow().clone())
        .flatten();
    if let Some(pass) = active {
        return pass;
    }

    let pass = Pass::begin(scope);
    if scope.keeps::<CurrentPass>() {
        scope.kept::<CurrentPass, _>(|slot| *slot.0.borrow_mut() = Some(pass.clone()));
    } else {
        scope.keep(CurrentPass(RefCell::new(Some(pass.clone()))));
    }
    let ending = pass.clone();
    cx.defer(move |_cx| {
        scope.try_kept::<CurrentPass, _>(|slot| {
            slot.0.borrow_mut().take();
        });
        ending.end();
    });
    pass
}

pub(crate) fn drawn(scope: Scope) -> AnyView {
    scope
        .try_kept::<AnyView, _>(|view| view.clone())
        .expect("a mounted gpui view keeps its AnyView")
}

fn failed(cx: &mut App, error: anyhow::Error) -> AnyView {
    let said = SharedString::from(format!("{error:#}"));
    let entity = cx.new(|_| MountError(Some(said)));
    entity.into()
}

fn blank(cx: &mut App) -> AnyView {
    let entity = cx.new(|_| MountError(None));
    entity.into()
}

struct MountError(Option<SharedString>);

impl gpui::Render for MountError {
    fn render(&mut self, _window: &mut GpuiWindow, _cx: &mut Context<Self>) -> impl IntoElement {
        div().when_some(self.0.clone(), |el, text| {
            el.text_color(gpui::red()).child(text)
        })
    }
}

/// A deferred page or layout mount, including its owned parameters.
#[must_use = "a mount declaration must be returned from an outlet"]
pub struct Mount {
    install: Box<dyn FnOnce(&mut App, &Pass) -> anyhow::Result<Scope>>,
    kept: bool,
}

/// Describes a child without installing it. The [`outlet`](LayoutCx::outlet)
/// supplies its scope.
pub fn mount<S: Mountable>(params: S::Params) -> Mount {
    Mount {
        install: Box::new(move |gpui, pass| {
            pass.mount::<S, _>(&params, |cx| S::install(gpui, cx, &params))
        }),
        kept: false,
    }
}

impl Mount {
    /// Keeps the child asleep when its route is left.
    pub fn keep(mut self) -> Self {
        self.kept = true;
        self
    }

    fn install(self, gpui: &mut App, pass: &Pass) -> anyhow::Result<Scope> {
        let scope = (self.install)(gpui, pass)?;
        if self.kept {
            pass.keep(scope);
        }
        Ok(scope)
    }
}

/// What a layout mounted: the child's view, or why it did not mount.
///
/// Drawn as it is - `.child(cx.mount::<Services>(&()))`. One that failed
/// draws what went wrong in its place, and the others beside it stand.
#[must_use = "a mounted child shows only where it is drawn"]
pub struct Child {
    pass: Pass,
    mounted: Result<Scope, anyhow::Error>,
    view: AnyView,
}

impl Child {
    /// Keeps the child asleep when a later render leaves it out, instead of
    /// letting it go: it comes back as it was left.
    pub fn keep(self) -> Self {
        if let Ok(scope) = &self.mounted {
            self.pass.keep(*scope);
        }
        self
    }

    /// Why it did not mount, when it did not.
    pub fn failure(&self) -> Option<&anyhow::Error> {
        self.mounted.as_ref().err()
    }

    /// The child's view, or the error it failed with.
    pub fn view(self) -> AnyView {
        self.view
    }
}

impl IntoElement for Child {
    type Element = gpui::ViewElement<AnyView>;

    fn into_element(self) -> Self::Element {
        self.view.into_element()
    }
}

/// A way to ask an entity to draw again, without naming its type.
#[derive(Clone)]
pub struct Refresher(Rc<dyn Fn()>);

impl Refresher {
    /// A refresher for the entity `cx` belongs to.
    pub fn of<T: 'static>(cx: &Context<'_, T>) -> Self {
        let weak: WeakEntity<T> = cx.weak_entity();
        let app: AsyncApp = cx.to_async();
        Self(Rc::new(move || {
            let weak = weak.clone();
            let app = app.clone();
            app.spawn(async move |cx| {
                let _ = weak.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }))
    }

    /// What a subscription calls when the thing it watches has changed.
    pub fn refresh(&self) {
        (self.0)();
    }
}

pub(crate) struct GpuiDraws;

impl guinea_core::draws::Draws for GpuiDraws {
    type Reader = Refresher;

    fn redraw(&self, readers: guinea_core::draws::Readers<'_, Refresher>) {
        for refresher in readers {
            refresher.refresh();
        }
    }
}
