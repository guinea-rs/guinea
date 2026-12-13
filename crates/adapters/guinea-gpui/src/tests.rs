use gpui::{AppContext as _, HeadlessAppContext, Window, px, size};
use guinea_app::app::{GuineaHost, roots};
use guinea_router::mount::mounted;

use super::*;
use crate::drawn;

#[derive(Clone, Default, Debug, PartialEq)]
struct Count(u32);

#[guinea_macros::reducer]
fn count(this: &mut Count, by: u32) {
    this.0 += by;
}

guinea_macros::feature! {
    Counter {
        exports { Count }
    }
}

#[guinea_macros::installs]
fn counter(cx: &Install) -> anyhow::Result<Counter> {
    let count = cx.state::<Count>().plain();
    Ok(Counter(count))
}

#[derive(Clone, PartialEq, Debug, Routable)]
enum Screen {
    First,
    Second,
    Broken,
}

struct TestApp {
    host: GuineaHost,
    cx: HeadlessAppContext,
    root: Option<roots::Root>,
}

impl TestApp {
    fn new() -> Self {
        let platform = gpui_platform::current_platform(true);
        let text_system = platform.text_system();
        Self {
            host: GuineaHost::new(),
            cx: HeadlessAppContext::new(text_system),
            root: None,
        }
    }

    fn open<L: Mountable<Params = ()>>(&mut self, start: Option<Screen>) -> (Scope, Option<Navigator<Screen>>) {
        let main = roots::Root::under(&self.host.context());
        let scope = main.scope();
        self.root = Some(main);
        roots::set_label(scope, MAIN);
        scope.drawn_by(GpuiDraws);

        let nav = start.map(|route| Navigator::open(scope, route));
        let pass = Pass::begin(scope);
        let root = pass
            .mount::<L, ()>(&(), |cx| L::install(&mut self.cx.app.borrow_mut(), cx, &()))
            .expect("root mounts");
        pass.end();
        let content = drawn(root);

        let _ = self.cx.open_window(size(px(800.0), px(600.0)), move |_, cx| {
            cx.new(|_| RootView { content })
        });
        self.cx.run_until_parked();
        (scope, nav)
    }

    fn parked(&self) {
        self.cx.run_until_parked();
    }
}

struct RootView {
    content: AnyView,
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.content.clone()
    }
}

#[derive(Default)]
struct CounterPage;

#[page]
impl Page for CounterPage {
    fn install(cx: &Install<()>) -> anyhow::Result<Self> {
        cx.install::<Counter>(&())?;
        Ok(Self)
    }

    fn render(&mut self, cx: &mut PageCx<'_, '_, Self>) -> impl IntoElement {
        let (count, _) = cx.read::<Count>();
        div().child(format!("count: {}", count.0))
    }
}

#[derive(Default)]
struct Shell;

#[layout]
impl Layout for Shell {
    fn render(&mut self, cx: &mut LayoutCx<'_, '_, Self>) -> impl IntoElement {
        let content = cx.outlet::<Screen>(|route| match route {
            Screen::First => mount::<CounterPage>(()).keep(),
            Screen::Second => mount::<SecondPage>(()),
            Screen::Broken => mount::<BrokenPage>(()),
        });
        div().child(content)
    }
}

#[derive(Default)]
struct SecondPage;

#[page]
impl Page for SecondPage {
    fn render(&mut self, _cx: &mut PageCx<'_, '_, Self>) -> impl IntoElement {
        div().child("second")
    }
}

struct BrokenPage;

#[page]
impl Page for BrokenPage {
    fn install(_cx: &Install<()>) -> anyhow::Result<Self> {
        anyhow::bail!("missing dependency")
    }

    fn render(&mut self, _cx: &mut PageCx<'_, '_, Self>) -> impl IntoElement {
        div()
    }
}

#[test]
fn a_page_reads_a_reducer_in_its_own_scope() {
    let mut test = TestApp::new();
    let (window, _) = test.open::<CounterPage>(None);
    let page = mounted(window)[0].0;

    assert_eq!(page.binding::<Count>().get().0, 0);
    page.binding::<Count>().push(3);
    test.parked();
    assert_eq!(page.binding::<Count>().get().0, 3);
    assert!(page.is_awake());
}

fn page_under(shell: Scope) -> (Scope, &'static str) {
    let awake: Vec<_> = mounted(shell)
        .into_iter()
        .filter(|(scope, _)| scope.is_awake())
        .collect();
    assert_eq!(awake.len(), 1);
    awake[0]
}

#[test]
fn outlet_keeps_a_kept_route_asleep_and_drops_an_unkept_one() {
    let mut test = TestApp::new();
    let (window, Some(nav)) = test.open::<Shell>(Some(Screen::First)) else {
        unreachable!()
    };
    let shell = mounted(window)[0].0;
    let (first, name) = page_under(shell);
    assert!(name.ends_with("CounterPage"));

    nav.to(Screen::Second);
    test.parked();
    assert!(first.is_alive());
    assert!(!first.is_awake(), "kept page sleeps when left");
    assert!(page_under(shell).1.ends_with("SecondPage"));

    let second = page_under(shell).0;
    nav.to(Screen::First);
    test.parked();
    assert!(!second.is_alive(), "unkept page is removed when left");
    assert!(first.is_awake(), "kept page wakes when returned to");
}

#[test]
fn a_failed_mount_holds_the_previous_page_and_reports_why() {
    let mut test = TestApp::new();
    let (window, Some(nav)) = test.open::<Shell>(Some(Screen::First)) else {
        unreachable!()
    };
    let shell = mounted(window)[0].0;
    let (first, _) = page_under(shell);

    nav.to(Screen::Broken);
    test.parked();

    let failure = nav.failure().expect("failure recorded on navigator");
    assert!(format!("{failure:#}").contains("missing dependency"));
    assert_eq!(page_under(shell).0, first, "previous page held");
    assert!(first.is_awake());
}
