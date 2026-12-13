# Working on guinea

The application layer for Rust GUI. This file is the map; it does not repeat
what the sources or the book already say.

## Where the documentation lives

**Start with the book, not the sources.** It carries what the API reference
cannot: what the pieces are for, how they fit, and why they are shaped the way
they are. It is markdown in this repository:

[`landing/src/content/docs/introduction.md`](landing/src/content/docs/introduction.md)

Per-item reference is rustdoc: `cargo doc --open` for the working tree.

## Layout

```
crates/guinea-core       scopes, actors, the bus, state, observability
crates/guinea-app        features, plugins, services, the host and its roots, the harness
crates/guinea-router     keyed mounting, navigators, slots, deep links
crates/guinea-macros     #[installs], feature!, actor!, #[reducer], #[handler], derive(Routable)
crates/guinea-trace      the causal trace and the JSON log layer
crates/guinea-mark       names for what tests and tools reach for on screen
crates/guinea-meta*      app.toml read at build time, its constants at run time
crates/guinea-codegen    for build.rs: inputs read and watched, files written only when they change
crates/adapters/*        backends: winui (the main one), iced, eframe, gpui, ratatui, slint
crates/guinea            the facade users depend on: re-exports and the tests across crates
crates/vendor/*          pre-release windows-rs crates the WinUI backend builds on
examples/                todo-core and five todo frontends, each its own workspace
landing/                 the landing page and the book (Astro + Starlight)
xtask/                   docs sync, profiling and the local Perfetto viewer
tools/perfetto/          typed Perfetto plugin, SQL templates and pinned UI build
tools/guinea-profile/    standalone recording, conversion and Perfetto viewer
```

Plugins - settings, window geometry, localisation, devtools - live in
[guinea-plugins](https://github.com/guinea-rs/guinea-plugins).

## Toolchain and build profiles

Ordinary local and CI builds use the exact Rust 1.100.0 toolchain, including
standalone examples and vendored workspaces. The published MSRV remains 1.95
(1.100 for `guinea-gpui`, matching gpui); MSRV validation is a separate
compatibility check, not the normal compiler.
Dev, test, release and bench profiles disable debug information (`debug = 0`).
Enable symbols explicitly for a debugging or profiling session only; do not
change global cache settings or remove existing build artifacts as part of this.

## Profiling and Perfetto

Before recording or analyzing a profile, read
[`tools/perfetto/AGENT_GUIDE.md`](tools/perfetto/AGENT_GUIDE.md).
It covers recording modes, UI navigation, SQL, metric interpretation and evidence
to include in an investigation.

Use the standalone `guinea-profile` binary for recording and viewing:
`guinea-profile record -- <executable> <arguments>` and
`guinea-profile view <directory>`. It records CPU and Guinea events, merges them,
serves stock Perfetto with the Guinea plugin and initializes dashboards. It never
builds the application. `cargo xtask profile` only builds the reference todo
application with symbols and delegates to this CLI; Cargo target options on that
wrapper remain available. See the guide for installation and symbol settings.
`--no-open` serves without opening a browser; `--no-ui` records only.
Do not hand-assemble servers, dashboard JSON or environment-variable recipes.

Windows requires WSL for the UI build and Windows Performance Toolkit for CPU
recording. The package and its checks are documented in
[`tools/perfetto/README.md`](tools/perfetto/README.md). UI text is English.

## Checks

What CI runs, and what a change should pass before it is pushed:

```bash
cargo build --workspace --all-targets
cargo test --workspace
cargo xtask docs --check
cargo build -p guinea --no-default-features
```

## Releases

The publish workflow creates a GitHub Release with generated notes only
after crate publication succeeds. Update the workspace version and internal
dependency requirements together; do not tag a release before its checks pass.

A release request includes publishing the standard GitHub Release, not just
pushing a version commit or a tag. The release body must contain meaningful
notes: the changes, their user-facing effects, and migration steps for breaking
API changes. GitHub's generated Full Changelog link alone is not release notes.
Use the publish workflow to create the release, then fill its body on GitHub;
do not create local release-notes files. Verify crate
publication and the published, non-draft GitHub Release before reporting the
release as complete, and give the user its link.

## Working on the book

Two locales over the same tree: English at `landing/src/content/docs/`, Russian
under `ru/` beside it. A page added to one belongs in the other, and a change
to one lands with the change to the other.

The book has two parts: **Application layer** (backend-independent logic,
state, communication and resource lifetimes) and **Backend integration**
(windows, pages/layouts, mounting, routing and rendering). The explicit
sidebar in `landing/astro.config.mjs` defines their reading order; add a new
chapter there, in its part. Existing `concepts/` URLs remain stable.

**Code in the book is not written in the book.** A page asks for a block by
name:

```markdown
<!-- shown: introduction: a feature -->
<!-- /shown -->
```

and `cargo xtask docs` fills it from the test that marked the same name:

```rust
//@show introduction: a feature
...
//@show-end
```

A test made for a page is `book_<page>.rs` in the crate whose API it shows.
Both locales draw from the same marks, so the code on the two pages cannot
drift apart; only the prose is translated. `//@hide` .. `//@unhide` is what a
block runs and does not show. The grammar is the
[`shown`](https://github.com/guinea-rs/shown) crate's.

**To change an example: change the test, run it, run `cargo xtask docs`.**
Editing the fenced block in the page is wasted work; the next run overwrites
it, and `--check` fails CI until it does.

Where the backends differ, a page shows the same example on each, as tabs - a
container directive per backend inside `::::backends`:

```markdown
::::backends
:::winui
<!-- shown: winui: a page -->
<!-- /shown -->
:::
:::egui
<!-- shown: egui: a page -->
<!-- /shown -->
:::
::::
```

The tabs are `landing/src/backends.mjs`; the reader's choice holds across the
page and the next visit. The documented backends are WinUI and egui. Their
examples live in `book_<page>_<backend>.rs` in the facade, under the backend's
feature; CI runs the egui ones with `--features eframe,harness`.

Diagrams are Mermaid fences, not ASCII art: an agent reads a graph from text
reliably and a two-dimensional picture of one badly. ASCII is for trees.

To see the book: `npm --prefix landing run dev`, then
<http://localhost:4321/guinea/introduction/>.
