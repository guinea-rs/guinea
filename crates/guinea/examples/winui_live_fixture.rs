#[cfg(windows)]
mod native {
    use guinea::winui::reactor::*;
    use guinea::winui::{
        Install, Layout, LayoutCx, MarkExt, Page, PageCx, UpdateCx, Window, WindowContextExt,
        layout, mount, page,
    };

    #[derive(Clone, Debug, PartialEq, guinea::Routable)]
    enum Route {
        Main,
        About,
    }

    #[derive(Default)]
    struct Shell;

    #[layout]
    impl Layout for Shell {
        fn view(&self, cx: &mut LayoutCx<'_, '_, Self>) -> View {
            let nav = cx.navigate::<Route>();
            let native = cx.with_native_window(|window| window.as_raw() as usize);
            let toolbar = StackPanel::new()
                .orientation(Orientation::Horizontal)
                .children((
                    Button::new()
                        .automation_id("go-main")
                        .content("Main")
                        .on_click(nav.to_handler(Route::Main)),
                    Button::new()
                        .automation_id("go-about")
                        .content("About")
                        .on_click(nav.to_handler(Route::About)),
                    TextBlock::new()
                        .automation_id("layout-native-window")
                        .text(native.map_or_else(String::new, |handle| handle.to_string())),
                    Button::new()
                        .automation_id("show-auxiliary")
                        .content("Show auxiliary")
                        .on_click(cx.show_window(
                            Window::of::<Auxiliary>()
                                .named("auxiliary")
                                .title("Guinea auxiliary")
                                .visuals(WindowVisuals::new().client_size(420.0, 280.0)),
                        )),
                ));
            let page = cx.outlet::<Route>(|route| match route {
                Route::Main => mount::<Fixture>(()).keep(),
                Route::About => mount::<About>(()),
            });
            Grid::new()
                .rows([GridLength::Auto, GridLength::Star(1.0)])
                .children((toolbar, Grid::new().grid_row(1).children((page,))))
                .into()
        }
    }

    #[derive(Default)]
    struct About;

    #[page]
    impl Page for About {
        fn leaving(&self) -> guinea::winui::Verdict {
            guinea::winui::Verdict::ask(guinea::winui::Ask::new(
                "Leave this page?",
                "Leave fixture page",
                "Stay on fixture page",
            ))
        }

        fn view(&self, _: &mut PageCx<'_, '_, Self>) -> View {
            TextBlock::new()
                .automation_id("about")
                .text("About this fixture")
                .into()
        }
    }

    struct Increment;

    impl guinea::Mark for Increment {
        fn name(&self) -> &'static str {
            "increment"
        }
    }

    #[derive(Default)]
    struct Auxiliary(u32);

    #[page]
    impl Page for Auxiliary {
        type Message = ();

        fn update(&mut self, (): (), _: &mut UpdateCx<'_, Self>) {
            self.0 += 1;
        }

        fn view(&self, cx: &mut PageCx<'_, '_, Self>) -> View {
            StackPanel::new().children((
                Button::new().automation_id("aux-increment").content("Increment").on_click(cx.forward()),
                TextBlock::new().automation_id("aux-count").text(self.0.to_string()),
            )).into()
        }
    }

    struct Fixture {
        count: u32,
        selected: Option<usize>,
        window: usize,
    }

    #[derive(Clone, Copy)]
    enum Message {
        Increment,
        SelectRow(usize),
    }

    #[page]
    impl Page for Fixture {
        type Message = Message;

        fn install(cx: &Install) -> anyhow::Result<Self> {
            let (window, root) = cx
                .with_native_window(|window| (window.as_raw() as usize, window.root_id()))
                .ok_or_else(|| anyhow::anyhow!("fixture mounted before its HWND was available"))?;
            assert_eq!(guinea::app::roots::of(cx.__scope()), Some(root));
            Ok(Self { count: 0, selected: None, window })
        }

        fn update(&mut self, message: Message, _: &mut UpdateCx<'_, Self>) {
            match message {
                Message::Increment => self.count += 1,
                Message::SelectRow(index) => self.selected = Some(index),
            }
        }

        fn view(&self, cx: &mut PageCx<'_, '_, Self>) -> View {
            let select = cx.on(Message::SelectRow);
            let rows = VirtualSource::new(0, 256, Key::from, move |index| -> View {
                let select = select.clone();
                if index == 129 {
                    return Border::new()
                        .automation_id("pointer-row")
                        .height(36.0)
                        .background(Color::transparent())
                        .content(
                            TextBlock::new()
                                .automation_id("pointer-row-label")
                                .text("Row 129"),
                        )
                        .on_pointer_pressed(move |event: PointerEventInfo| {
                            if event.is_left_button_pressed {
                                select.call(index);
                            }
                        })
                        .into();
                }
                Button::new()
                    .automation_id(format!("row-{index}"))
                    .height(36.0)
                    .content(format!("Row {index}"))
                    .on_click(move || {
                        select.call(index);
                    })
                    .into()
            });

            let controls = StackPanel::new().spacing(4.0).children((
                TextBlock::new()
                    .automation_id("page-native-window")
                    .text(self.window.to_string()),
                Button::new()
                    .mark(Increment)
                    .content("Increment")
                    .on_click(cx.on(|()| Message::Increment)),
                TextBlock::new()
                    .automation_id("count")
                    .text(format!("Count: {}", self.count)),
                TextBlock::new()
                    .automation_id("selected")
                    .text(self.selected.map_or_else(
                        || "No row selected".into(),
                        |row| format!("Selected: {row}"),
                    )),
            ));
            let list = ScrollViewer::new()
                .grid_row(1)
                .automation_id("rows-scroll")
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .content(
                    ItemsRepeater::new()
                        .automation_id("rows")
                        .virtual_source(rows),
                );
            Grid::new()
                .rows([GridLength::Auto, GridLength::Star(1.0)])
                .children((controls, list))
                .into()
        }
    }

    pub fn run() -> anyhow::Result<()> {
        guinea::winui::run(|_| {
            Ok(Window::of::<Shell>()
                .named("fixture")
                .title("Guinea live test fixture")
                .at(Route::Main))
        })
    }
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    native::run()
}

#[cfg(not(windows))]
fn main() {}
