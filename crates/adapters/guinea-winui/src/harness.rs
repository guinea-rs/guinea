//! A page or a layout with no window.
//!
//! Mounted on reactor's recording runtime: the native tree it would build is
//! read back as data, and its messages and clicks are delivered the way the
//! window would deliver them. It lives in a segment of guinea-app's
//! `Harness`, so everything it sets off runs in the seed's order and on the
//! test's clock.
//!
//! A page that reads what a layout above it exports is mounted below that
//! layout: the layout into `h.segment()`, the page into `h.child()`. A layout
//! mounts what it mounts, as it would in a window - a layout with an outlet
//! needs a navigator to draw it from, opened with
//! [`mount_at`](Mounted::mount_at).

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use guinea_app::app::{Act, Harness, Segment};
use guinea_core::feature::Dispatch;
use guinea_core::mark::Mark;
use guinea_core::scope::{Reducer, Scope};
use guinea_router::navigator::{Navigator, Routable};
use windows_reactor::{
    Callback, ComponentNode, CompositionHostEvent, ContentDialogResult, PointerEventInfo, View,
    component,
};
use windows_reactor::test::{
    ComponentHost,
    EventCall, EventDispatch, EventId, EventValue, ImperativeRequest, Mutation, ObjectType,
    Observation, Property, RealizationRequest,
    RealizedContainer, RecordingAdapter, RelationId, RetainedGraph, SelectionChange,
};

pub use windows_reactor::test::{ObjectId as NodeId, PropertyId, PropertyValue};

use crate::run::{Chrome, Rooted, Window};
use crate::winui::{Mountable, Shown, Signal};

/// How many messages one pass may run before it looks again.
const TURNS: usize = 64;

enum EventPayload {
    Unit,
    PointerEventInfo(PointerEventInfo),
    Selection(SelectionChange),
}

fn event_call(listener: EventValue, payload: EventPayload) -> EventCall {
    match (listener, payload) {
        (EventValue::Unit(callback), EventPayload::Unit) => EventCall::Unit(callback),
        (EventValue::PointerEventInfo(callback), EventPayload::PointerEventInfo(value)) =>
            EventCall::PointerEventInfo(callback, value),
        (EventValue::Selection(callback), EventPayload::Selection(value)) =>
            EventCall::Selection(callback, value),
        _ => panic!("event payload does not match its listener"),
    }
}

/// What the host calls the one component it mounts.
const ROOT: &str = "mounted";

/// Every place a control holds a child, in the order they read on screen - a
/// `NavigationView`'s pane before its content, a header before what it heads.
const RELATIONS: &[RelationId] = &[
    RelationId::Children,
    RelationId::LeftHeader,
    RelationId::Header,
    RelationId::RightHeader,
    RelationId::PaneCustomContent,
    RelationId::MenuItems,
    RelationId::FooterMenuItems,
    RelationId::PaneFooter,
    RelationId::Pane,
    RelationId::Content,
    RelationId::OnContent,
    RelationId::OffContent,
    RelationId::Items,
    RelationId::TabItems,
    RelationId::PrimaryCommands,
    RelationId::SecondaryCommands,
    RelationId::Roots,
];

/// The controls a click turns over, by kind: the event that says so, the
/// state it turns, and whether a click turns it back. A radio button does
/// not: a click only ever checks it.
const FLIPS: &[(ObjectType, EventId, PropertyId, bool)] = &[
    (ObjectType::ToggleSwitch, EventId::Toggled, PropertyId::IsOn, true),
    (ObjectType::CheckBox, EventId::IsCheckedChanged, PropertyId::IsChecked, true),
    (ObjectType::ToggleButton, EventId::IsCheckedChanged, PropertyId::IsChecked, true),
    (ObjectType::RadioButton, EventId::Checked, PropertyId::IsChecked, false),
];

type Sender<M> = Rc<dyn Fn(Signal<M>) -> bool>;

/// A component's sender, the segment type it was made for, and the host it
/// is in once that host has [claimed](claim) it.
struct Remembered {
    owner: Option<u64>,
    segment: TypeId,
    send: Box<dyn Any>,
}

thread_local! {
    static SENDERS: RefCell<Vec<Remembered>> = const { RefCell::new(Vec::new()) };
    static WINDOW: RefCell<Option<(Scope, Box<dyn Any>)>> = const { RefCell::new(None) };
}

/// The scope and the navigator a window's root opened, kept for
/// [`Mounted::routed`].
pub(crate) fn remember_window<R: Routable>(window: Scope, navigator: &Navigator<R>) {
    WINDOW.with(|kept| *kept.borrow_mut() = Some((window, Box::new(navigator.clone()))));
}

/// What a mounted page's or layout's component answers to, kept as it is
/// created. Whose it is is not known yet: the reactor does not say which
/// host creates a component, so the host that ran claims it afterwards.
pub(crate) fn remember<S: 'static, M: 'static>(send: impl Fn(Signal<M>) -> bool + 'static) {
    let send: Sender<M> = Rc::new(send);
    SENDERS.with(|senders| {
        senders.borrow_mut().push(Remembered {
            owner: None,
            segment: TypeId::of::<S>(),
            send: Box::new(send),
        });
    });
}

/// Makes the components host `owner` just created its own.
fn claim(owner: u64) {
    SENDERS.with(|senders| {
        for remembered in senders.borrow_mut().iter_mut() {
            remembered.owner.get_or_insert(owner);
        }
    });
}

/// Lets go of what host `owner` made, as it goes.
fn release(owner: u64) {
    SENDERS.with(|senders| {
        senders
            .borrow_mut()
            .retain(|remembered| remembered.owner != Some(owner));
    });
}

/// The sender of the `S` host `owner` made last.
fn sender<S: 'static, M: 'static>(owner: u64) -> Sender<M> {
    SENDERS.with(|senders| {
        senders
            .borrow()
            .iter()
            .rev()
            .filter(|remembered| remembered.owner == Some(owner))
            .find(|remembered| remembered.segment == TypeId::of::<S>())
            .and_then(|remembered| remembered.send.downcast_ref::<Sender<M>>())
            .cloned()
            .unwrap_or_else(|| panic!("{} is not mounted", std::any::type_name::<S>()))
    })
}

/// A host with no window for `root`, recording every batch it applies - a
/// list says how long it is only in the batch that sets its source. What it
/// creates is `owner`'s.
fn host(owner: u64, root: ComponentNode) -> ComponentHost<RecordingAdapter> {
    let mut adapter = RecordingAdapter::new();
    adapter.record_batches(true);

    let host = ComponentHost::mount(adapter, [root]);
    claim(owner);

    host
}

fn next_owner() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A drag with the left button, for [`Mounted::drag`]: down on an element,
/// moved by `dx`, `dy` in even steps, and up.
///
/// There is no layout under the harness, so the coordinates are what the
/// drag says: `x`, `y` start where [`from`](Self::from) puts them inside the
/// element and `window_x`, `window_y` where [`window_from`](Self::window_from)
/// puts them in the window, and both move by the same steps.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    dx: f64,
    dy: f64,
    steps: usize,
    from: (f64, f64),
    window: (f64, f64),
    lost: bool,
}

impl Drag {
    /// By `dx`, `dy`, in four moves, from a point one unit inside the
    /// element's corner - and the same point of the window.
    pub fn by(dx: f64, dy: f64) -> Self {
        Self {
            dx,
            dy,
            steps: 4,
            from: (1.0, 1.0),
            window: (1.0, 1.0),
            lost: false,
        }
    }

    /// In `steps` moves rather than four.
    pub fn steps(self, steps: usize) -> Self {
        Self {
            steps: steps.max(1),
            ..self
        }
    }

    /// Where inside the element the button goes down: `x`, `y`.
    pub fn from(self, x: f64, y: f64) -> Self {
        Self {
            from: (x, y),
            ..self
        }
    }

    /// Where in the window the button goes down: `window_x`, `window_y`.
    pub fn window_from(self, x: f64, y: f64) -> Self {
        Self {
            window: (x, y),
            ..self
        }
    }

    /// Ends with the capture lost and no release - the system taking the
    /// pointer away mid-drag.
    pub fn lost(self) -> Self {
        Self { lost: true, ..self }
    }

    fn at(&self, step: usize, held: bool) -> PointerEventInfo {
        let part = step as f64 / self.steps as f64;
        let (dx, dy) = (self.dx * part, self.dy * part);

        PointerEventInfo {
            x: self.from.0 + dx,
            y: self.from.1 + dy,
            window_x: self.window.0 + dx,
            window_y: self.window.1 + dy,
            is_left_button_pressed: held,
            ..Default::default()
        }
    }

    fn pressed(&self, captures: bool) -> PointerEventInfo {
        PointerEventInfo {
            capture_succeeded: Some(captures),
            is_captured: captures,
            ..self.at(0, true)
        }
    }

    fn moved(&self, step: usize) -> PointerEventInfo {
        self.at(step, true)
    }

    fn released(&self) -> PointerEventInfo {
        self.at(self.steps, false)
    }
}

/// One element of what a page drew, as a snapshot keeps it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Node {
    /// Which it is, for [`Mounted::property`] and [`Mounted::at`]. Not part
    /// of a snapshot: it changes from run to run.
    #[serde(skip)]
    pub at: NodeId,
    /// The control's type.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Its `AutomationId` - the mark every page and layout carries on its
    /// border, and any the page set itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

impl Node {
    /// The first element here, depth first, that shows `text`.
    pub fn find_text(&self, text: &str) -> Option<&Node> {
        self.first(&|node| node.text.as_deref() == Some(text))
    }

    /// The unique element here carrying `mark`; panics on ambiguous matches.
    pub fn find(&self, mark: impl Mark) -> Option<&Node> {
        let name = mark.name();
        let mut matches = Vec::new();
        let mut pending = vec![(self, format!("/{}", self.kind))];
        while let Some((node, path)) = pending.pop() {
            if node.id.as_deref() == Some(name) { matches.push((node, path.clone())); }
            for (index, child) in node.children.iter().enumerate().rev() {
                pending.push((child, format!("{path}/{}[{index}]", child.kind)));
            }
        }
        if matches.len() > 1 {
            ambiguous_mark(name, &matches.iter().map(|(_, path)| path.clone()).collect::<Vec<_>>());
        }
        matches.first().map(|(node, _)| *node)
    }

    fn first(&self, test: &dyn Fn(&Node) -> bool) -> Option<&Node> {
        if test(self) {
            return Some(self);
        }

        self.children.iter().find_map(|child| child.first(test))
    }
}

/// A page or a layout mounted with no window, in a segment of a [`Harness`].
pub struct Mounted<'h, S> {
    harness: &'h Harness,
    host: ComponentHost<RecordingAdapter>,
    /// How many of the batches the adapter recorded have been read.
    read: usize,
    /// The items brought into view so far, by list and index.
    realized: HashMap<(NodeId, usize), NodeId>,
    /// How many items each list holds, as it last said.
    counts: HashMap<NodeId, usize>,
    /// The window's scope, when a whole window is [mounted](Self::routed).
    window: Option<Scope>,
    /// The navigator it was mounted with, when it was - at a route, or as a
    /// window: a `Navigator<R>` for its route type.
    navigator: Option<Box<dyn Any>>,
    /// What the window's guard is asking, when a whole window is mounted.
    asking: Option<Box<dyn Fn() -> Option<guinea_core::guard::Ask>>>,
    /// The sizes the test laid marked elements out at, in the order given.
    sizes: Vec<(&'static str, f64, f64)>,
    /// The size each composition host was last told, by its observation.
    told: HashMap<(NodeId, u64), (f64, f64)>,
    /// Who the host is, to the components it makes.
    owner: u64,
    kind: PhantomData<S>,
    /// The segment it is mounted into, kept for as long as it is: dropped
    /// after the page, the way leaving a page tears down its scope.
    segment: Segment<'h>,
}

impl<S> Drop for Mounted<'_, S> {
    fn drop(&mut self) {
        release(self.owner);
    }
}

impl<'h, S: Mountable> Mounted<'h, S> {
    /// Installs `S` into `segment` - what its `install` installs, and the node
    /// it starts as - and mounts it, the way a layout above it would.
    pub fn mount(segment: Segment<'h>, params: S::Params) -> anyhow::Result<Self> {
        Self::mount_with(segment, params, |view| view)
    }

    /// [`mount`](Self::mount), with the view handed to `wrap` first - for
    /// what a layout above it would give it, such as a context:
    /// `|page| provide(&SCHEME, scheme, page)`.
    pub fn mount_with(
        segment: Segment<'h>,
        params: S::Params,
        wrap: impl FnOnce(View) -> View,
    ) -> anyhow::Result<Self> {
        let cx = segment.context();
        cx.__scope().drawn_by(crate::winui::Reactor);
        guinea_router::mount::root::<S>(cx.__scope());
        S::install(cx, &params)?;
        let view = crate::winui::drawn(cx.__scope());

        let owner = next_owner();
        let host = host(owner, component::<Shown>(ROOT, wrap(view)));

        let mut mounted = Self {
            harness: segment.harness(),
            host,
            read: 0,
            realized: HashMap::new(),
            counts: HashMap::new(),
            window: None,
            navigator: None,
            asking: None,
            sizes: Vec::new(),
            told: HashMap::new(),
            owner,
            kind: PhantomData,
            segment,
        };
        mounted.settle();

        Ok(mounted)
    }

    /// [`mount`](Self::mount), with a navigator over `R` opened at `route`
    /// in `segment` first: what `cx.navigate::<R>()` finds, and what a
    /// layout's outlet draws from. It moves as the application's would, and
    /// [`navigator`](Self::navigator) says where it went.
    pub fn mount_at<R: Routable>(segment: Segment<'h>, params: S::Params, route: R) -> anyhow::Result<Self> {
        let navigator = Navigator::open(segment.context().__scope(), route);

        let mut mounted = Self::mount(segment, params)?;
        mounted.navigator = Some(Box::new(navigator));

        Ok(mounted)
    }

    /// Hands the page or layout one of its own messages, as a widget's
    /// callback would.
    pub fn send(&mut self, message: S::Message) {
        let send = sender::<S, S::Message>(self.owner);
        let delivered = send(Signal::Node(message));
        assert!(delivered, "{} no longer takes messages", std::any::type_name::<S>());

        self.turn();
    }
}

impl<'h, S: 'static> Mounted<'h, S> {
    /// Reports a logical client size to this window and settles its views.
    pub fn set_window_area(&mut self, size: guinea_app::app::windows::Size) {
        guinea_app::app::windows::set_window_area(
            self.window.unwrap_or_else(|| self.segment.scope()),
            size,
        );
        self.settle();
    }

    /// Changes whether this window is presented and settles its views.
    /// The scope and producers remain alive; views using `when_presented`
    /// remove their native content while false and rebuild when true.
    pub fn set_presented(&mut self, presented: bool) {
        guinea_app::app::windows::set_presentation(
            self.window.unwrap_or_else(|| self.segment.scope()),
            presented,
            false,
        );
        self.settle();
    }

    /// The segment it is mounted into: to install more there, or to read
    /// what a page there reads.
    pub fn segment(&self) -> &Segment<'h> {
        &self.segment
    }

    /// The navigator over `R` it was mounted with. Panics when it was not
    /// mounted [at a route](Self::mount_at) of type `R`, or as a window
    /// [over one](Mounted::routed).
    pub fn navigator<R: Routable>(&self) -> Navigator<R> {
        self.navigator
            .as_ref()
            .and_then(|navigator| navigator.downcast_ref::<Navigator<R>>())
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "{} was not mounted with a navigator over {} - use `Mounted::mount_at`",
                    std::any::type_name::<S>(),
                    std::any::type_name::<R>()
                )
            })
    }

    /// The question a guard is asking, if one is: what the dialog the root
    /// puts up says.
    pub fn question(&self) -> Option<String> {
        let asking = self.asking.as_ref().unwrap_or_else(|| {
            panic!(
                "{} is not a window mounted with `Mounted::routed`",
                std::any::type_name::<S>()
            )
        });
        asking().map(|ask| ask.text.to_string())
    }

    /// Answers the guard's question the way the dialog's buttons do: `true`
    /// for the one that lets the navigation go on.
    pub fn answer(&mut self, confirm: bool) -> Act<'h> {
        assert!(
            self.question().is_some(),
            "no guard is asking anything:\n{:#?}",
            self.tree()
        );
        let (dialog, open) = self
            .host
            .adapter()
            .content_dialog(self.page_root())
            .expect("a route tree mounted with `routed` keeps a dialog for a guard's question");
        assert!(open, "a guard is asking, but its dialog is not shown");

        let result = match confirm {
            true => ContentDialogResult::Primary,
            false => ContentDialogResult::None,
        };

        let harness = self.harness;
        let act = harness.record("answer", || {
            let answered = self
                .host
                .test_adapter_mut()
                .complete_content_dialog(dialog, result);
            assert!(answered, "the dialog was not waiting for an answer");
            self.turn();
        });
        self.settle();
        act
    }

    fn window(&self) -> Scope {
        self.window.unwrap_or_else(|| {
            panic!(
                "{} is not a window mounted with `Mounted::routed`",
                std::any::type_name::<S>()
            )
        })
    }

    /// Clicks what carries `mark` the way a pointer would - see
    /// [`click_at`](Self::click_at) for the route it takes - and hands back
    /// what the click set off, as an action named after the mark.
    pub fn click(&mut self, mark: impl Mark) -> Act<'h> {
        let root = self.page_root();
        let found = self.marked(root, &mark);
        self.click_at(found, mark.name(), mark.name())
    }

    /// [`click`](Self::click) for what shows `text` and carries no mark.
    pub fn click_text(&mut self, text: &str) -> Act<'h> {
        let root = self.page_root();
        let found = self.showing(root, text);
        self.click_at(found, text, "click")
    }

    /// Drags what carries `mark` the way a pointer would, and hands back what
    /// the drag set off, as an action named after the mark.
    ///
    /// The button goes down on the element and on everything above it that
    /// listens. The first of those that captures the pointer on press takes
    /// the moves and the release from then on, bubbling up from it; with no
    /// capture, all of them hear everything. As in a window, the capture is
    /// lost just *before* the release arrives, so a drag that cancels itself
    /// on a lost capture never drops. See [`Drag`] for the coordinates.
    pub fn drag(&mut self, mark: impl Mark, drag: Drag) -> Act<'h> {
        let root = self.page_root();
        let found = self.marked(root, &mark);
        self.drag_at(found, drag, mark.name(), mark.name())
    }

    /// Lays the element marked `mark` out at `width` by `height`, at a scale
    /// of 1. The harness has no layout of its own: without this, a
    /// composition host - what a chart or any painted view draws on - never
    /// hears a size, and a pointer over it maps to nothing.
    ///
    /// Every host at or under the element hears it as
    /// `CompositionHostEvent::Metrics`, at once and again whenever it is
    /// observed anew - a redraw that binds a new element keeps the size. A
    /// later size for the same mark replaces this one.
    pub fn size(&mut self, mark: impl Mark, width: f64, height: f64) {
        let root = self.page_root();
        self.marked(root, &mark);

        let name = mark.name();
        self.sizes.retain(|(sized, ..)| *sized != name);
        self.sizes.push((name, width, height));

        self.settle();
    }

    /// The first element, depth first, that carries `mark`.
    pub fn find(&self, mark: impl Mark) -> Option<NodeId> {
        self.unique_marked(self.root()?, mark.name())
    }

    /// The first element, depth first, that shows `text`.
    pub fn find_text(&self, text: &str) -> Option<NodeId> {
        self.first_showing(self.root()?, text)
    }

    /// The part of the page that carries `mark`, to find and click in.
    pub fn within(&mut self, mark: impl Mark) -> Within<'_, 'h, S> {
        let root = self.page_root();
        let found = self.marked(root, &mark);

        Within {
            mounted: self,
            root: found,
        }
    }

    /// Item `index` of the first list on the page, brought into view the way
    /// scrolling to it would - a list builds only the items on screen, and
    /// with no screen, none until asked.
    pub fn item(&mut self, index: usize) -> Within<'_, 'h, S> {
        let root = self.page_root();
        let found = self.realize(root, index);

        Within {
            mounted: self,
            root: found,
        }
    }

    /// How many items the first list on the page holds - built or not.
    pub fn item_count(&mut self) -> usize {
        let root = self.page_root();
        self.count(root)
    }

    /// The first item of the first list for which `test` holds, bringing
    /// items into view in order until one does.
    pub fn item_where(&mut self, test: impl Fn(&Node) -> bool) -> Within<'_, 'h, S> {
        let root = self.page_root();
        let found = self.first_item(root, test);

        Within {
            mounted: self,
            root: found,
        }
    }

    /// The first item of the first list that shows `text` somewhere in it.
    pub fn item_with_text(&mut self, text: &str) -> Within<'_, 'h, S> {
        self.item_where(|item| item.find_text(text).is_some())
    }

    /// Every item of the first list, each brought into view.
    pub fn items(&mut self) -> Vec<Node> {
        let root = self.page_root();
        self.all_items(root)
    }

    /// What the element `node` has for `property`, if it was ever set.
    pub fn property(&self, node: NodeId, property: PropertyId) -> Option<&PropertyValue> {
        self.graph()
            .properties(node)?
            .iter()
            .find(|set| set.id == property)
            .map(|set| &set.value)
    }

    fn graph(&self) -> &RetainedGraph {
        self.host.runtime().graph()
    }

    /// What `node` calls when `event` happens, if it listens for it.
    fn listener(&self, node: NodeId, event: EventId) -> Option<EventValue> {
        self.graph()
            .events(node)?
            .iter()
            .find(|listening| listening.id == event)
            .map(|listening| listening.value.clone())
    }

    /// Raises `event` on `node` the way the control would, if it listens.
    fn raise(&mut self, node: NodeId, event: EventId, payload: EventPayload) {
        if let Some(listener) = self.listener(node, event) {
            self.host
                .queue_event(EventDispatch::new(node, event, event_call(listener, payload)));
        }
    }

    /// The part of the page from `node` down - one found in a [`Node`], say,
    /// to click or read without a mark of its own.
    pub fn at(&mut self, node: NodeId) -> Within<'_, 'h, S> {
        Within {
            mounted: self,
            root: node,
        }
    }

    fn list_of(&self, under: NodeId) -> NodeId {
        self.list(under)
            .unwrap_or_else(|| panic!("there is no list here:\n{:#?}", self.node(under)))
    }

    fn count(&mut self, under: NodeId) -> usize {
        let list = self.list_of(under);
        self.note_counts();
        self.counts.get(&list).copied().unwrap_or(0)
    }

    /// Reads what the lists said of their length since the last look.
    fn note_counts(&mut self) {
        let batches = self.host.adapter().batches();
        let said: Vec<(NodeId, usize)> = batches[self.read..]
            .iter()
            .flatten()
            .filter_map(|mutation| match mutation {
                Mutation::SetVirtualSource {
                    object, keys, ..
                } => Some((*object, keys.len())),
                _ => None,
            })
            .collect();
        self.read = batches.len();
        self.counts.extend(said);
    }

    fn first_item(&mut self, under: NodeId, test: impl Fn(&Node) -> bool) -> NodeId {
        let count = self.count(under);

        for index in 0..count {
            let item = self.realize(under, index);
            if test(&self.node(item)) {
                return item;
            }
        }

        panic!("none of the {count} items matches:\n{:#?}", self.all_items(under))
    }

    fn all_items(&mut self, under: NodeId) -> Vec<Node> {
        let count = self.count(under);

        (0..count)
            .map(|index| {
                let item = self.realize(under, index);
                self.node(item)
            })
            .collect()
    }

    fn marked(&self, under: NodeId, mark: &impl Mark) -> NodeId {
        let name = mark.name();
        self.unique_marked(under, name)
            .unwrap_or_else(|| panic!("nothing here is marked {name:?}:\n{:#?}", self.node(under)))
    }

    fn showing(&self, under: NodeId, text: &str) -> NodeId {
        self.first_showing(under, text)
            .unwrap_or_else(|| panic!("nothing here shows {text:?}:\n{:#?}", self.node(under)))
    }

    /// The list at or under `under`, with item `index` realized in it.
    fn realize(&mut self, under: NodeId, index: usize) -> NodeId {
        let list = self.list_of(under);
        if let Some(item) = self.realized.get(&(list, index))
            && self.graph().kind(*item).is_some()
        {
            return *item;
        }

        let source_revision = self
            .source_revision(list)
            .expect("a list has a source");
        let from = self.host.adapter().batches().len();
        self.host.queue_realization(RealizationRequest::Realize {
            collection: list,
            container: RealizedContainer(index as u64 + 1),
            index,
            source_revision,
        });
        self.settle();

        let item = self.host.adapter().batches()[from..]
            .iter()
            .flatten()
            .find_map(|mutation| match mutation {
                Mutation::Realize {
                    parent,
                    index: at,
                    child,
                    ..
                } if *parent == list && *at == index => Some(*child),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the list has no item {index}"));
        self.realized.insert((list, index), item);

        item
    }

    fn list(&self, under: NodeId) -> Option<NodeId> {
        self.first(under, |node| self.source_revision(node).is_some())
    }

    fn source_revision(&self, node: NodeId) -> Option<u64> {
        self.host.adapter().batches().iter().rev()
            .flat_map(|batch| batch.iter().rev())
            .find_map(|mutation| match mutation {
                Mutation::SetVirtualSource { object, source_revision, .. } if *object == node => {
                    Some(*source_revision)
                }
                _ => None,
            })
    }

    /// What `node` holds, in order: what sits in each place it holds a child,
    /// items brought into view among them, then its flyout's content -
    /// closed or open, as an `Expander`'s content is walked folded or not.
    fn below(&self, node: NodeId) -> Vec<NodeId> {
        let graph = self.graph();
        let adapter = self.host.adapter();
        if graph.kind(node).is_none() {
            return Vec::new();
        }

        let mut below = Vec::new();
        for relation in RELATIONS {
            below.extend(graph.child(node, *relation));
            if let Some(children) = adapter.children(node, *relation) {
                below.extend_from_slice(children);
            }
        }
        below.extend(adapter.flyout(node).map(|(content, _)| content));

        below
    }

    fn kind(&self, node: NodeId) -> Option<ObjectType> {
        self.graph().kind(node)
    }

    fn kind_name(&self, node: NodeId) -> String {
        self.kind(node)
            .map(|kind| format!("{kind:?}"))
            .unwrap_or_else(|| "?".to_string())
    }

    /// If `node` is a control a click turns over, the event that says so, the
    /// state it turns and what it turns it to: the opposite of what it shows
    /// now, or on for one that does not turn back.
    fn flip(&self, node: NodeId) -> Option<(NodeId, EventId, PropertyId, bool)> {
        let kind = self.kind(node)?;
        let (_, event, state, turns_back) = FLIPS.iter().find(|(flips, ..)| *flips == kind)?;

        let now = bool_of(self.property(node, *state)) == Some(true);

        Some((node, *event, *state, !(*turns_back && now)))
    }

    /// Selects `item` in the `NavigationView` it sits in, the way clicking it
    /// would: the view hears its selection changed to the item's tag.
    fn select(&mut self, item: NodeId, parents: &HashMap<NodeId, NodeId>) {
        let mut above = parents.get(&item).copied();
        while let Some(node) = above {
            if self.kind(node) == Some(ObjectType::NavigationView) {
                break;
            }
            above = parents.get(&node).copied();
        }

        let view = above.unwrap_or_else(|| {
            panic!(
                "a NavigationViewItem outside a NavigationView:\n{:#?}",
                self.node(item)
            )
        });

        let tag = text_of(self.property(item, PropertyId::Tag));
        self.raise(
            view,
            EventId::SelectionChanged,
            EventPayload::Selection(SelectionChange {
                item: Some(item),
                value: tag.map(Into::into),
            }),
        );
    }

    /// A click as WinUI routes one: the pointer bubbles up from `found`
    /// through every element listening for it, and stops at a button, which
    /// takes the pointer for its own click, at a `NavigationViewItem`, which
    /// selects itself, or at a switch, a check box, a toggle button or a
    /// radio button, which turns over - the switch to the opposite of what it
    /// shows, the radio button only ever on. Nothing inside a disabled
    /// control takes it at all.
    fn click_at(&mut self, found: NodeId, label: &str, name: &'static str) -> Act<'h> {
        let parents = self.parents();
        self.refuse_disabled(found, &parents, label, "clicked");

        let mut bubbled = Vec::new();
        let mut button = None;
        let mut item = None;
        let mut flipped = None;
        let mut at = Some(found);

        while let Some(node) = at {
            if let Some(flip) = self.flip(node) {
                flipped = Some(flip);
                break;
            }
            if self.listener(node, EventId::Click).is_some() {
                button = Some(node);
                break;
            }
            if self.kind(node) == Some(ObjectType::NavigationViewItem) {
                item = Some(node);
                break;
            }
            if self.listener(node, EventId::PointerReleased).is_some() {
                bubbled.push(node);
            }
            at = parents.get(&node).copied();
        }

        assert!(
            button.is_some() || item.is_some() || flipped.is_some() || !bubbled.is_empty(),
            "{label:?} is on the page, but nothing at or above it listens for a click"
        );

        let released = PointerEventInfo::default();
        let pressed = PointerEventInfo {
            is_left_button_pressed: true,
            ..released
        };
        for node in &bubbled {
            self.pointer(*node, EventId::PointerPressed, pressed);
        }
        for node in &bubbled {
            self.pointer(*node, EventId::PointerReleased, released);
        }
        if let Some(item) = item {
            self.select(item, &parents);
        }
        if let Some((control, event, state, to)) = flipped {
            self.turn_over(control, event, state, to);
        }
        if let Some(button) = button {
            self.raise(button, EventId::Click, EventPayload::Unit);
        }

        let harness = self.harness;
        harness.record(name, || {
            self.turn();
        })
    }

    /// A drag as WinUI routes one. The pointer goes down with the left button
    /// on `found` and everything above it listening; the first of those that
    /// captures the pointer on press takes the moves and the release from
    /// then on, bubbling up from it. Without a capture every one of them
    /// hears all of it. The view draws again after each step, as it would
    /// between frames.
    ///
    /// The capture is lost *before* the release is heard: the reactor
    /// releases the capture on the way into its release handler, and WinUI
    /// raises the loss right there.
    fn drag_at(&mut self, found: NodeId, drag: Drag, label: &str, name: &'static str) -> Act<'h> {
        let parents = self.parents();
        self.refuse_disabled(found, &parents, label, "dragged");

        let mut path = vec![found];
        while let Some(parent) = parents.get(path.last().expect("starts with `found`")) {
            path.push(*parent);
        }

        assert!(
            path.iter()
                .any(|node| self.listener(*node, EventId::PointerPressed).is_some()),
            "{label:?} is on the page, but nothing at or above it listens for the pointer going down"
        );

        let captured = path.iter().position(|node| {
            bool_of(self.property(*node, PropertyId::CapturePointerOnPress)) == Some(true)
        });
        let held = path[captured.unwrap_or(0)..].to_vec();
        let capture = captured.map(|at| path[at]);

        let harness = self.harness;
        harness.record(name, || {
            for node in &path {
                let pressed = drag.pressed(Some(*node) == capture);
                self.pointer(*node, EventId::PointerPressed, pressed);
            }
            self.turn();

            for step in 1..=drag.steps {
                for node in &held {
                    self.pointer(*node, EventId::PointerMoved, drag.moved(step));
                }
                self.turn();
            }

            if let Some(capture) = capture {
                self.pointer(capture, EventId::PointerCaptureLost, drag.released());
            }
            if !drag.lost {
                for node in &held {
                    self.pointer(*node, EventId::PointerReleased, drag.released());
                }
            }
            self.turn();
        })
    }

    /// Panics if `found` is inside a disabled control, which takes no input.
    fn refuse_disabled(
        &self,
        found: NodeId,
        parents: &HashMap<NodeId, NodeId>,
        label: &str,
        done: &str,
    ) {
        let mut above = Some(found);
        while let Some(node) = above {
            if self.disabled(node) {
                let disabled = self.node(node);
                panic!(
                    "{label:?} cannot be {done}: it is inside a disabled {}\n{disabled:#?}",
                    disabled.kind,
                );
            }
            above = parents.get(&node).copied();
        }
    }

    /// Whether `node` is a control set to disabled - which takes no input, and
    /// neither does anything inside it.
    fn disabled(&self, node: NodeId) -> bool {
        bool_of(self.property(node, PropertyId::IsEnabled)) == Some(false)
    }

    /// The pointer `event` on `node`, carried the way the element listens
    /// for it: with the pointer's state, or with nothing.
    fn pointer(&mut self, node: NodeId, event: EventId, info: PointerEventInfo) {
        let payload = match self.listener(node, event) {
            Some(EventValue::Unit(_)) => EventPayload::Unit,
            _ => EventPayload::PointerEventInfo(info),
        };
        self.raise(node, event, payload);
    }

    /// Turns `control` over to `to` the way WinUI does: the state changes on
    /// the control, and the event that says so comes with it.
    fn turn_over(&mut self, control: NodeId, event: EventId, state: PropertyId, to: bool) {
        let value = match self.property(control, state) {
            Some(PropertyValue::OptionalBool(_)) => PropertyValue::OptionalBool(Some(to)),
            _ => PropertyValue::Bool(to),
        };
        let observation = Observation::SetProperty {
            object: control,
            property: Property { id: state, value },
        };

        let dispatch = self.listener(control, event).map(|listener| {
            let call = match listener {
                EventValue::OptionalBool(callback) => EventCall::OptionalBool(callback, Some(to)),
                EventValue::Bool(callback) => EventCall::Bool(callback, to),
                _ => panic!("toggle listener has an incompatible type"),
            };
            EventDispatch::new(control, event, call)
        });

        self.host
            .test_adapter_mut()
            .queue_native_event(Some(observation), dispatch);
    }

    /// Runs everything until nothing is left: the harness's work, then what
    /// reached the page, then the page drawing again - as often as one sets
    /// off another.
    pub fn settle(&mut self) {
        loop {
            let ran = self.harness.settled() + self.turn();
            if ran == 0 {
                return;
            }
        }
    }

    /// The outermost element the page drew: what the border it is shown in
    /// holds.
    fn root(&self) -> Option<NodeId> {
        let graph = self.graph();
        let shown = *graph.children(graph.root()?, RelationId::Children)?.first()?;
        graph.child(shown, RelationId::Content)
    }

    fn page_root(&self) -> NodeId {
        self.root().expect("a mounted page has drawn something")
    }

    /// What the page drew, from its outermost element down.
    pub fn tree(&self) -> Node {
        self.node(self.page_root())
    }

    fn first(&self, under: NodeId, test: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        let mut unseen = vec![under];

        while let Some(node) = unseen.pop() {
            if test(node) {
                return Some(node);
            }

            unseen.extend(self.below(node).into_iter().rev());
        }

        None
    }

    fn unique_marked(&self, under: NodeId, name: &str) -> Option<NodeId> {
        let mut matches = Vec::new();
        let mut pending = vec![under];
        while let Some(node) = pending.pop() {
            if self.mark_of(node).as_deref() == Some(name) { matches.push(node); }
            pending.extend(self.below(node).into_iter().rev());
        }
        if matches.len() > 1 {
            let parents = self.parents();
            let paths = matches.iter().map(|found| {
                let mut parts = Vec::new();
                let mut node = *found;
                loop {
                    let parent = parents.get(&node).copied();
                    let index = parent.and_then(|parent| self.below(parent).iter().position(|child| *child == node)).unwrap_or(0);
                    parts.push(format!("{:?}[{index}]", self.kind(node).unwrap()));
                    if node == under { break; }
                    let Some(parent) = parent else { break; };
                    node = parent;
                }
                parts.reverse();
                format!("/{}", parts.join("/"))
            }).collect::<Vec<_>>();
            ambiguous_mark(name, &paths);
        }
        matches.first().copied()
    }

    fn first_showing(&self, under: NodeId, text: &str) -> Option<NodeId> {
        self.first(under, |node| self.text(node).as_deref() == Some(text))
    }

    /// What a text block shows - a text box's text is what was typed into
    /// it, not something on the page to find.
    fn text(&self, node: NodeId) -> Option<String> {
        match self.kind(node)? {
            ObjectType::TextBlock => text_of(self.property(node, PropertyId::Text)),
            _ => None,
        }
    }

    fn mark_of(&self, node: NodeId) -> Option<String> {
        text_of(self.property(node, PropertyId::AutomationId))
    }

    fn node(&self, node: NodeId) -> Node {
        Node {
            at: node,
            kind: self.kind_name(node),
            text: self.text(node),
            id: self.mark_of(node),
            children: self
                .below(node)
                .into_iter()
                .map(|child| self.node(child))
                .collect(),
        }
    }

    /// The element each element sits in - all a pointer bubbles through.
    fn parents(&self) -> HashMap<NodeId, NodeId> {
        let mut parents = HashMap::new();
        let mut unseen: Vec<NodeId> = self.root().into_iter().collect();

        while let Some(node) = unseen.pop() {
            for child in self.below(node) {
                parents.insert(child, node);
                unseen.push(child);
            }
        }

        parents
    }

    /// One pass of what the window would do between frames: deliver the
    /// events waiting for the page, then let its components update and draw.
    fn turn(&mut self) -> usize {
        let drained = self.host.drain(TURNS);
        let measured = self.measure();
        claim(self.owner);

        drained.dispatched + drained.dropped + measured
    }

    /// Tells each composition host under a [sized](Self::size) element the
    /// size it is at - once per size, and again when it is observed anew.
    fn measure(&mut self) -> usize {
        if self.sizes.is_empty() {
            return 0;
        }
        let Some(root) = self.root() else {
            return 0;
        };

        let mut hosts: Vec<((NodeId, u64), Callback<CompositionHostEvent>)> = Vec::new();
        for request in self.host.adapter().imperatives() {
            match request {
                ImperativeRequest::ObserveCompositionHost {
                    object,
                    observation,
                    callback,
                } => hosts.push(((*object, *observation), callback.clone())),
                ImperativeRequest::RevokeObservation {
                    object,
                    observation,
                } => hosts.retain(|(observed, _)| *observed != (*object, *observation)),
                _ => {}
            }
        }

        let mut sized = HashMap::new();
        for (name, width, height) in &self.sizes {
            let Some(element) = self.unique_marked(root, name) else {
                continue;
            };

            let mut unseen = vec![element];
            while let Some(node) = unseen.pop() {
                sized.insert(node, (*width, *height));
                unseen.extend(self.below(node));
            }
        }

        let mut told = 0;
        for (observed, callback) in hosts {
            let Some(&(width, height)) = sized.get(&observed.0) else {
                continue;
            };
            if self.told.insert(observed, (width, height)) == Some((width, height)) {
                continue;
            }

            callback.call(CompositionHostEvent::Metrics {
                width,
                height,
                scale: 1.0,
            });
            told += 1;
        }

        told
    }
}

impl Mounted<'_, ()> {
    /// Every place `R` names, each in a window of `L` of its own, drawn and
    /// settled.
    ///
    /// What a read that reaches nothing, or a fill nobody placed, would first
    /// show a user, all of it at once: the error names every route that
    /// failed and what it said. A route whose fields have no `Default` cannot
    /// be made here, and is named as not mounted - mount it with
    /// [`routed`](Mounted::routed) and the value it needs.
    ///
    /// A read in a branch the first draw does not take is not covered.
    pub fn each_route<L, R>(harness: &Harness) -> anyhow::Result<()>
    where
        L: Mountable<Params = ()>,
        R: Routable,
    {
        let mut failed = Vec::new();

        for sample in R::samples() {
            let route = match sample {
                Ok(route) => route,
                Err(name) => {
                    failed.push(format!(
                        "`{name}` was not mounted: a field of its route has no `Default`"
                    ));
                    continue;
                }
            };

            let name = route.name();
            let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Mounted::routed::<L>(harness, route).map(|mut mounted| {
                    mounted.settle();
                    mounted.failure()
                })
            }));
            match drawn {
                Ok(Ok(None)) => {}
                Ok(Ok(Some(failure))) => failed.push(format!("`{name}`: {failure}")),
                Ok(Err(error)) => failed.push(format!("`{name}`: {error:#}")),
                Err(panic) => failed.push(format!("`{name}`: {}", said(&*panic))),
            }
        }

        match failed.is_empty() {
            true => Ok(()),
            false => Err(anyhow::anyhow!(
                "{} of the routes of `{}` failed:\n{}",
                failed.len(),
                guinea_router::observability::short(std::any::type_name::<R>()),
                failed.join("\n")
            )),
        }
    }
}

/// What a panic said, when it said it in text.
fn said(panic: &(dyn Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|said| said.to_string()))
        .unwrap_or_else(|| "a panic that said nothing in text".to_string())
}

impl<'h, R: Routable> Mounted<'h, R> {
    /// A window of `L` at `initial`, mounted the way the application opens
    /// one: a navigator over `R` of its own, and `L` mounted under it.
    ///
    /// Navigation happens here - through [`navigate`](Self::navigate), or a
    /// click that ends in a navigator - and what the layouts mount follows
    /// it as in the application: the pages and layouts left behind lose their
    /// scopes, actors and timers, and the new ones install, start and draw
    /// where the outlet above them is. What the harness provides reaches
    /// everything mounted, whenever it is. A guard's question goes up as the
    /// window's dialog - see [`answer`](Self::answer).
    ///
    /// ```
    /// # use guinea_app::feature::Install;
    /// # use guinea_core::actor::In;
    /// # use guinea_core::feature::Push;
    /// # use guinea_macros::{Mark, actor, feature, handler, installs, reducer};
    /// # use guinea_winui::harness::Mounted;
    /// # use guinea_winui::reactor::{TextBlock, View};
    /// # use guinea_winui::{Layout, LayoutCx, MarkExt, Page, PageCx, Routable, layout, page};
    /// # #[derive(Mark)]
    /// # enum ProcessesMark {
    /// #     Loading,
    /// # }
    /// # #[derive(Clone, PartialEq, Debug, Routable)]
    /// # enum Route {
    /// #     Processes,
    /// #     Services,
    /// # }
    /// # #[derive(Default, Clone, PartialEq, Debug)]
    /// # struct Listing {
    /// #     loaded: bool,
    /// # }
    /// # #[reducer]
    /// # fn listing(this: &mut Listing, loaded: bool) {
    /// #     this.loaded = loaded;
    /// # }
    /// # #[derive(Clone, Debug)]
    /// # struct Load;
    /// # #[derive(Debug)]
    /// # struct Loader {
    /// #     push: Push<Listing>,
    /// # }
    /// # actor! {
    /// #     Loader {
    /// #         handlers { Load }
    /// #     }
    /// # }
    /// # #[handler]
    /// # fn load(In(this, _, _): In<Loader, Load>) {
    /// #     this.push.send(true);
    /// # }
    /// # feature! {
    /// #     Listed {
    /// #         exports { Listing }
    /// #     }
    /// # }
    /// # #[installs]
    /// # fn listed(cx: &Install) -> anyhow::Result<Listed> {
    /// #     let (listing, loader) = cx.state::<Listing>().driven_by(|push| Loader { push });
    /// #     loader.send(Load);
    /// #     Ok(Listed(listing))
    /// # }
    /// # #[derive(Default)]
    /// # struct Processes;
    /// # #[page]
    /// # impl Page for Processes {
    /// #     fn install(ctx: &Install) -> anyhow::Result<Self> {
    /// #         ctx.install::<Listed>(&())?;
    /// #         Ok(Self)
    /// #     }
    /// #     fn view(&self, cx: &mut PageCx<'_, '_, Self>) -> View {
    /// #         let (listing, _) = cx.read::<Listing>();
    /// #         match listing.loaded {
    /// #             true => TextBlock::new().text("processes").into(),
    /// #             false => TextBlock::new().text("loading").mark(ProcessesMark::Loading).into(),
    /// #         }
    /// #     }
    /// # }
    /// # #[derive(Default)]
    /// # struct Services;
    /// # #[page]
    /// # impl Page for Services {
    /// #     fn view(&self, _cx: &mut PageCx<'_, '_, Self>) -> View {
    /// #         TextBlock::new().text("services").into()
    /// #     }
    /// # }
    /// # #[derive(Default)]
    /// # struct Shell;
    /// # #[layout]
    /// # impl Layout for Shell {
    /// #     fn view(&self, cx: &mut LayoutCx<'_, '_, Self>) -> View {
    /// #         cx.outlet::<Route>(|route| match route {
    /// #             Route::Processes => guinea_winui::mount::<Processes>(()),
    /// #             Route::Services => guinea_winui::mount::<Services>(()),
    /// #         })
    /// #     }
    /// # }
    /// # guinea_app::app::check(4, |h| {
    /// # let routed = || -> anyhow::Result<()> {
    /// let mut app = Mounted::routed::<Shell>(&h, Route::Processes)?;
    /// app.navigate(Route::Services);
    /// app.navigate(Route::Processes);
    /// assert!(app.find(ProcessesMark::Loading).is_none());
    /// # Ok(())
    /// # };
    /// # routed().unwrap();
    /// # });
    /// ```
    pub fn routed<L: Mountable<Params = ()>>(harness: &'h Harness, initial: R) -> anyhow::Result<Self> {
        Self::from_window(harness, Window::of::<L>().at(initial))
    }

    /// Mounts the actual window returned by the application's setup function.
    /// It must declare a navigator over `R` with `Window::at`.
    ///
    /// ```
    /// use guinea_app::app::Harness;
    /// use guinea_winui::{Layout, LayoutCx, Routable, Window, layout};
    /// use guinea_winui::harness::Mounted;
    /// use guinea_winui::reactor::{TextBlock, View};
    ///
    /// #[derive(Clone, PartialEq, Debug, Routable)]
    /// enum Route { Home }
    ///
    /// #[derive(Default)]
    /// struct Shell;
    ///
    /// #[layout]
    /// impl Layout for Shell {
    ///     fn view(&self, _cx: &mut LayoutCx<'_, '_, Self>) -> View {
    ///         TextBlock::new().text("Home").into()
    ///     }
    /// }
    ///
    /// let harness = Harness::new(0);
    /// let window = Window::of::<Shell>().at(Route::Home);
    /// let mounted = Mounted::<Route>::from_window(&harness, window).unwrap();
    /// assert!(mounted.find_text("Home").is_some());
    /// ```
    pub fn from_window(harness: &'h Harness, window: Window) -> anyhow::Result<Self> {
        let rooted = Rooted {
            app: harness.application(),
            window,
        };

        let owner = next_owner();
        let host = host(owner, component::<Shown>(ROOT, View::component::<Chrome>(rooted)));

        let (window, navigator) = WINDOW
            .with(|kept| kept.borrow_mut().take())
            .expect("a window opens its navigator as it is created");
        let navigator = *navigator
            .downcast::<Navigator<R>>()
            .expect("the window's navigator is over the route it was opened at");
        let asking = navigator.clone();

        let mut mounted = Self {
            harness,
            host,
            read: 0,
            realized: HashMap::new(),
            counts: HashMap::new(),
            window: Some(window),
            navigator: Some(Box::new(navigator)),
            asking: Some(Box::new(move || asking.pending())),
            sizes: Vec::new(),
            told: HashMap::new(),
            owner,
            kind: PhantomData,
            segment: harness.segment(),
        };
        mounted.settle();

        Ok(mounted)
    }

    /// Goes to `to` the way a click on a navigating button does - guards,
    /// teardown and all - and hands back what the navigation set off.
    pub fn navigate(&mut self, to: R) -> Act<'h> {
        let navigator = self.navigator::<R>();

        let harness = self.harness;
        let act = harness.record("navigate", || {
            navigator.to(to);
            self.turn();
        });
        self.settle();
        act
    }

    /// Where the window is.
    pub fn route(&self) -> R {
        self.navigator::<R>()
            .current()
            .expect("a window's navigator is always somewhere")
    }

    /// Why the last place the window moved to did not mount, until it next
    /// moves.
    pub fn failure(&self) -> Option<String> {
        self.navigator::<R>().failure()
    }

    /// The layouts and pages mounted and awake now, outermost first, by type
    /// name.
    pub fn segments(&self) -> Vec<&'static str> {
        fn walk(scope: Scope, into: &mut Vec<&'static str>) {
            for (child, name) in guinea_router::mount::mounted(scope) {
                if child.is_awake() {
                    into.push(name);
                    walk(child, into);
                }
            }
        }

        let mut mounted = Vec::new();
        walk(self.window(), &mut mounted);
        mounted
    }

    /// Whether the layout or page `T` is mounted, and awake, now.
    pub fn is_mounted<T: 'static>(&self) -> bool {
        self.segments().contains(&std::any::type_name::<T>())
    }

    /// `S` as the mounted page or layout that claimed it holds it, wherever
    /// it sits. What nothing mounted claims is read the way
    /// [`Harness::state`] reads it.
    ///
    /// Panics when two mounted pages or layouts claim `S`: which one is meant
    /// is the test's to say, through [`Harness::over`].
    pub fn state<St: Reducer>(&self) -> Rc<St> {
        self.owning::<St>().state::<St>()
    }

    /// What a page reading `S` is handed to act with, from the mounted
    /// segment that claimed it. See [`state`](Self::state).
    pub fn dispatch<St: Reducer>(&self) -> Dispatch {
        self.owning::<St>().dispatch::<St>()
    }

    /// Acts on the feature that owns `S` in the mounted tree, and hands back
    /// what the action set off. See [`state`](Self::state).
    pub fn act<St: Reducer>(&self, action: impl Sized + 'static) -> Act<'h> {
        self.owning::<St>().act::<St>(action)
    }

    /// The scope in the window that claimed `S`, or the harness's own.
    fn owning<St: Reducer>(&self) -> Segment<'h> {
        let claiming: Vec<Scope> = self
            .window()
            .subtree()
            .into_iter()
            .filter(|scope| scope.is_awake() && scope.claims::<St>())
            .collect();
        match claiming.as_slice() {
            [] => self.harness.segment(),
            [one] => self.harness.over(*one),
            many => panic!(
                "{} is claimed by {} mounted pages and layouts - say which one with `Harness::over`",
                std::any::type_name::<St>(),
                many.len()
            ),
        }
    }
}

/// Part of a mounted page: what is found and clicked through it is found
/// under it, so the same mark in every row of a list names one thing again.
pub struct Within<'m, 'h, S> {
    mounted: &'m mut Mounted<'h, S>,
    root: NodeId,
}

impl<'h, S: 'static> Within<'_, 'h, S> {
    /// The part of this part that carries `mark`.
    pub fn within(self, mark: impl Mark) -> Self {
        let root = self.mounted.marked(self.root, &mark);
        Self { root, ..self }
    }

    /// Item `index` of the first list in this part - see [`Mounted::item`].
    pub fn item(self, index: usize) -> Self {
        let root = self.mounted.realize(self.root, index);
        Self { root, ..self }
    }

    /// See [`Mounted::item_count`].
    pub fn item_count(&mut self) -> usize {
        self.mounted.count(self.root)
    }

    /// See [`Mounted::item_where`].
    pub fn item_where(self, test: impl Fn(&Node) -> bool) -> Self {
        let root = self.mounted.first_item(self.root, test);
        Self { root, ..self }
    }

    /// See [`Mounted::item_with_text`].
    pub fn item_with_text(self, text: &str) -> Self {
        self.item_where(|item| item.find_text(text).is_some())
    }

    /// See [`Mounted::items`].
    pub fn items(&mut self) -> Vec<Node> {
        self.mounted.all_items(self.root)
    }

    /// What this part's outermost element has for `property`.
    pub fn property(&self, property: PropertyId) -> Option<&PropertyValue> {
        self.mounted.property(self.root, property)
    }

    pub fn find(&self, mark: impl Mark) -> Option<NodeId> {
        self.mounted.unique_marked(self.root, mark.name())
    }

    pub fn find_text(&self, text: &str) -> Option<NodeId> {
        self.mounted.first_showing(self.root, text)
    }

    /// Clicks what carries `mark` in this part - see [`Mounted::click`].
    pub fn click(self, mark: impl Mark) -> Act<'h> {
        let found = self.mounted.marked(self.root, &mark);
        self.mounted.click_at(found, mark.name(), mark.name())
    }

    pub fn click_text(self, text: &str) -> Act<'h> {
        let found = self.mounted.showing(self.root, text);
        self.mounted.click_at(found, text, "click")
    }

    /// Clicks this part itself: a row, to select it.
    pub fn click_here(self) -> Act<'h> {
        self.mounted.click_at(self.root, "this part", "click")
    }

    /// Drags what carries `mark` in this part - see [`Mounted::drag`].
    pub fn drag(self, mark: impl Mark, drag: Drag) -> Act<'h> {
        let found = self.mounted.marked(self.root, &mark);
        self.mounted.drag_at(found, drag, mark.name(), mark.name())
    }

    /// Drags this part itself.
    pub fn drag_here(self, drag: Drag) -> Act<'h> {
        self.mounted.drag_at(self.root, drag, "this part", "drag")
    }

    /// What this part drew, from its outermost element down.
    pub fn tree(&self) -> Node {
        self.mounted.node(self.root)
    }
}

fn text_of(value: Option<&PropertyValue>) -> Option<String> {
    match value? {
        PropertyValue::String(text) => Some(text.to_string()),
        _ => None,
    }
}

fn bool_of(value: Option<&PropertyValue>) -> Option<bool> {
    match value? {
        PropertyValue::Bool(on) => Some(*on),
        PropertyValue::OptionalBool(on) => *on,
        _ => None,
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod callback_tests;

#[cfg(test)]
mod presentation_tests;

fn ambiguous_mark(name: &str, paths: &[String]) -> ! {
    panic!("ambiguous mark {name:?}: {} matches in the search subtree\n{}\nNarrow the search with within()/at() or use distinct marks.",
        paths.len(), paths.iter().map(|path| format!("  - {path}")).collect::<Vec<_>>().join("\n"));
}
