#![cfg(all(windows, feature = "winui", feature = "recording-harness"))]

//! The WinUI examples on the book's page about pages and layouts, run.
//! `cargo xtask docs` copies what is between the marks into it.


use guinea::app::Harness;
use guinea::prelude::*;
use guinea::winui::harness::Mounted;

mod window_area {
    use super::*;
    use guinea::app::roots::Root;
    use guinea::app::windows::Size;
    use std::cell::Cell;

    thread_local! { static DRAWS: Cell<usize> = const { Cell::new(0) }; }

    //@show winui: window breakpoints
    use guinea::app::windows::Breakpoint;
    use guinea::winui::reactor::{TextBlock, View};
    use guinea::winui::{Layout, LayoutCx, layout};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Width {
        Compact,
        Regular,
        Wide,
    }

    impl Breakpoint for Width {
        fn for_width(width: f64) -> Self {
            match width {
                width if width >= 960.0 => Self::Wide,
                width if width >= 640.0 => Self::Regular,
                _ => Self::Compact,
            }
        }
    }

    #[derive(Default)]
    struct Responsive;

    #[layout]
    impl Layout for Responsive {
        fn view(&self, cx: &mut LayoutCx<'_, '_, Self>) -> View {
            //@hide
            DRAWS.update(|draws| draws + 1);
            //@unhide
            let width = cx.window_breakpoint::<Width>().unwrap_or(Width::Compact);
            let label = match width {
                Width::Compact => "Compact",
                Width::Regular => "Regular",
                Width::Wide => "Wide",
            };
            TextBlock::new().text(label).into()
        }
    }
    //@show-end

    #[derive(Default)]
    struct Dimensions;

    #[guinea::winui::page]
    impl guinea::winui::Page for Dimensions {
        fn view(&self, cx: &mut guinea::winui::PageCx<'_, '_, Self>) -> View {
            let text = cx.window_area().map_or_else(
                || "Waiting for size".to_owned(),
                |area| format!("{} × {}", area.width, area.height),
            );
            TextBlock::new().text(text).into()
        }
    }

    #[guinea::test(iterations = 4)]
    fn resize_window_updates_its_dimensions_and_only_redraws_at_category_changes(h: &mut Harness) {
        let secondary = Root::under(&h.application());
        let mut first = Mounted::<Responsive>::mount(h.child(), ()).unwrap();
        let mut dimensions = Mounted::<Dimensions>::mount(h.child(), ()).unwrap();
        let mut second = Mounted::<Responsive>::mount(h.over(secondary.scope()).child(), ()).unwrap();

        assert!(first.find_text("Compact").is_some());
        assert!(dimensions.find_text("Waiting for size").is_some());
        assert!(second.find_text("Compact").is_some());

        first.set_window_area(Size { width: 640.0, height: 480.0 });
        dimensions.settle();
        assert!(first.find_text("Regular").is_some());
        assert!(dimensions.find_text("640 × 480").is_some());

        let draws = DRAWS.get();
        first.set_window_area(Size { width: 710.0, height: 481.0 });
        dimensions.settle();
        second.settle();
        assert_eq!(DRAWS.get(), draws);
        assert!(dimensions.find_text("710 × 481").is_some());
        assert!(second.find_text("Compact").is_some());

        first.set_window_area(Size { width: 960.0, height: 481.0 });
        assert!(first.find_text("Wide").is_some());
        assert_eq!(DRAWS.get(), draws + 1);
        second.set_window_area(Size { width: 640.0, height: 481.0 });
        first.settle();
        assert!(first.find_text("Wide").is_some());
        assert!(second.find_text("Regular").is_some());
    }
}

mod counting {
    use super::*;

    #[derive(Default, Clone, PartialEq, Debug)]
    pub struct Count(pub u32);

    #[reducer]
    fn count(this: &mut Count, by: u32) {
        this.0 += by;
    }

    pub struct Add(pub u32);

    #[derive(Debug)]
    pub struct Counting {
        push: Push<Count>,
    }

    actor! {
        Counting {
            handlers { Add }
        }
    }

    #[handler]
    fn add(In(this, Add(by), _): In<Counting, Add>) {
        this.push.send(by);
    }

    feature! {
        pub Counter {
            exports { Count }
        }
    }

    #[installs]
    fn counter(cx: &Install) -> anyhow::Result<Counter> {
        let (count, _) = cx.state::<Count>().driven_by(|push| Counting { push });
        Ok(Counter(count))
    }
}

use counting::{Add, Count, Counter};

//@show winui: a page
use guinea::winui::reactor::{Button, StackPanel, TextBlock, View};
use guinea::winui::{MarkExt, Page, PageCx, UpdateCx, page};

#[derive(guinea::Mark)]
pub enum Marks {
    Add,
    Bigger,
}

pub struct CounterPage {
    step: u32,
}

pub enum Msg {
    Bigger,
}

#[page]
impl Page for CounterPage {
    type Message = Msg;

    fn install(cx: &Install) -> anyhow::Result<Self> {
        cx.install::<Counter>(&())?;
        Ok(Self { step: 1 })
    }

    fn update(&mut self, message: Msg, _cx: &mut UpdateCx<'_, Self>) {
        match message {
            Msg::Bigger => self.step += 1,
        }
    }

    fn view(&self, cx: &mut PageCx<'_, '_, Self>) -> View {
        let (count, dispatch) = cx.read::<Count>();
        let step = self.step;

        StackPanel::new()
            .children((
                TextBlock::new().text(format!("{} by {step}", count.0)),
                Button::new()
                    .content(TextBlock::new().text("Add"))
                    .on_click(move || dispatch.emit(Add(step)))
                    .mark(Marks::Add),
                Button::new()
                    .content(TextBlock::new().text("Bigger"))
                    .on_click(cx.on(|()| Msg::Bigger))
                    .mark(Marks::Bigger),
            ))
            .into()
    }
}
//@show-end

//@show winui: testing a page
#[guinea::test]
fn adds_the_step_it_was_told(h: &mut Harness) {
    let mut page = Mounted::<CounterPage>::mount(h.segment(), ()).unwrap();

    page.click(Marks::Bigger).settle();
    page.click(Marks::Add).settle();
    page.settle();

    assert!(page.find_text("2 by 2").is_some(), "{:#?}", page.tree());
}
//@show-end

mod shell {
    use super::*;
    use guinea::winui::{Layout, LayoutCx, Routable, layout};

    #[derive(Default)]
    pub struct About;

    #[page]
    impl Page for About {
        fn view(&self, _cx: &mut PageCx<'_, '_, Self>) -> View {
            TextBlock::new().text("guinea").into()
        }
    }

    //@show winui: a layout
    use guinea::winui::NavigatorExt;

    #[derive(Clone, PartialEq, Debug, Routable)]
    pub enum Place {
        Counter,
        About,
    }

    #[derive(Default)]
    pub struct Shell;

    #[layout]
    impl Layout for Shell {
        fn view(&self, cx: &mut LayoutCx<'_, '_, Self>) -> View {
            let nav = cx.navigate::<Place>();

            StackPanel::new()
                .children((
                    Button::new()
                        .content(TextBlock::new().text("About"))
                        .on_click(nav.to_callback(Place::About)),
                    cx.outlet::<Place>(|place| match place {
                        Place::Counter => guinea::winui::mount::<CounterPage>(()),
                        Place::About => guinea::winui::mount::<About>(()),
                    }),
                ))
                .into()
        }
    }
    //@show-end

    //@show winui: testing a layout
    #[guinea::test]
    fn the_about_button_moves_the_window(h: &mut Harness) {
        let mut shell = Mounted::<Shell>::mount_at(h.segment(), (), Place::Counter).unwrap();
        assert!(shell.find_text("0 by 1").is_some(), "{:#?}", shell.tree());

        shell.click_text("About").settle();
        shell.settle();

        assert_eq!(shell.navigator::<Place>().current(), Some(Place::About));
        assert!(shell.find_text("guinea").is_some(), "{:#?}", shell.tree());
    }
    //@show-end

    //@show winui: an application
    use guinea::winui::Window;

    fn app(_app: &mut FeatureBuilder) -> anyhow::Result<Window> {
        Ok(Window::of::<Shell>().title("Counter").at(Place::Counter))
    }

    //@show-end

    //@show winui: testing an application
    #[guinea::test]
    fn the_application_opens_at_its_declared_route(h: &mut Harness) {
        let window = h.app(app).unwrap();
        let mut shell = Mounted::<Place>::from_window(h, window).unwrap();
        assert_eq!(shell.route(), Place::Counter);
        assert!(shell.find_text("0 by 1").is_some());

        shell.click_text("About").settle();

        assert_eq!(shell.route(), Place::About);
        assert!(shell.find_text("guinea").is_some());
    }
    //@show-end
}

mod presented_content {
    use super::*;

    //@show winui: presented content
    use guinea::winui::{Page, PageCx, UpdateCx, page};
    use windows_reactor::{Button, StackPanel, TextBlock, View};

    #[derive(Default)]
    struct VisibleCounter(u32);

    #[page]
    impl Page for VisibleCounter {
        type Message = u32;

        fn update(&mut self, by: u32, _: &mut UpdateCx<'_, Self>) {
            self.0 += by;
        }

        fn view(&self, cx: &mut PageCx<'_, '_, Self>) -> View {
            let increment = cx.forward();
            // Keep persistent subscriptions and mounts before this boundary.
            cx.when_presented(|_cx| {
                StackPanel::new().children((
                    TextBlock::new().text(format!("count {}", self.0)),
                    Button::new().content("Increment").on_click(move || increment.call(1)),
                )).into()
            })
        }
    }
    //@show-end

    #[guinea::test]
    fn hidden_native_content_rebuilds_from_the_latest_page_state(h: &mut Harness) {
        let mut page = Mounted::<VisibleCounter>::mount(h.child(), ()).unwrap();
        page.click_text("Increment").settle();
        assert!(page.find_text("count 1").is_some());
        page.set_presented(false);
        page.send(2);
        page.settle();
        assert!(page.find_text("count 3").is_none());
        page.set_presented(true);
        assert!(page.find_text("count 3").is_some());
    }
}

mod dependencies {
    use super::*;
    use guinea::winui::{Layout, LayoutCx, layout};

    //@show winui: installation dependencies
    #[derive(Clone)]
    pub struct PageSettings(pub u32);

    feature! {
        pub Configuration {
            provides { PageSettings }
        }
    }

    #[installs]
    fn configuration(_app: &mut FeatureBuilder) -> anyhow::Result<Configuration> {
        Ok(Configuration(PageSettings(3)))
    }

    pub struct ConfiguredPage {
        step: u32,
    }

    #[page]
    impl Page for ConfiguredPage {
        fn install(_cx: &Install, settings: PageSettings) -> anyhow::Result<Self> {
            Ok(Self { step: settings.0 })
        }

        fn view(&self, _cx: &mut PageCx<'_, '_, Self>) -> View {
            TextBlock::new().text(format!("page {}", self.step)).into()
        }
    }
    //@show-end

    struct ConfiguredLayout(u32);

    #[layout]
    impl Layout for ConfiguredLayout {
        fn install(_cx: &Install, settings: PageSettings) -> anyhow::Result<Self> {
            Ok(Self(settings.0))
        }

        fn view(&self, cx: &mut LayoutCx<'_, '_, Self>) -> View {
            StackPanel::new().children((
                TextBlock::new().text(format!("layout {}", self.0)),
                cx.mount::<ConfiguredPage>(&()),
            )).into()
        }
    }

    #[guinea::test]
    fn page_and_layout_receive_declared_application_outputs(h: &mut Harness) {
        guinea::app::validate_declarations();
        h.app(|app| app.install::<Configuration>()).unwrap();
        let layout = Mounted::<ConfiguredLayout>::mount(h.segment(), ()).unwrap();
        assert!(layout.find_text("layout 3").is_some());
        assert!(layout.find_text("page 3").is_some());
    }
}
