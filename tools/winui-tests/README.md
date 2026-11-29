# WinUI integration tests

The default build uses the pinned upstream Reactor. Run the native scenarios
from the repository root with Windows App Runtime 2.6.4 or later installed.

```powershell
cargo build --locked -p guinea --example winui_live_fixture
powershell.exe -NoProfile -Mta -File tools/winui-tests/desktop.ps1 -Executable target/debug/examples/winui_live_fixture.exe -Scenario tools/winui-tests/scenario.ps1
```

The runner starts the scenario and its window on a private Win32 desktop.
Automation uses the application's controls, its real layout and Reactor's
normal callback delivery. Scenario scripts accept `-Executable` and `-PidFile`
and can use the functions in `uia.ps1`. The fixture checks scoped HWND access,
a marked action, virtual row realization and selection, and state after
navigation. It also hides a named window and checks that showing it again
retains its HWND and state. Cleanup closes the windows and waits for the
process to exit.
The runner allows 45 seconds per scenario. Pass `-TimeoutSeconds 120` for a
longer scenario.
`Test-Fixture` accepts a `-Close` callback that receives the fixture's window.
Use it for windows that cannot close through UI Automation's `WindowPattern`.

Run real pointer and keyboard input separately and serially. The pointer
scenario uses `winapp ui` on an unlocked input desktop. Run it directly when
the fixture can take the foreground.

```powershell
powershell.exe -NoProfile -Mta -File tools/winui-tests/native-input.ps1 -Executable target/debug/examples/winui_live_fixture.exe
```

Use `#[ignore = "requires an active desktop and foreground window"]` for Rust
tests with the same requirement.

During migration, CI also runs the existing recording assertions in a separate
Cargo invocation. `recording-harness` selects the released preview Reactor
for that invocation. Applications using upstream compile with their normal
features, and `test-utils` continues to expose the application-layer harness.

```powershell
cargo test --locked -p guinea -p guinea-winui --features guinea/recording-harness
```
