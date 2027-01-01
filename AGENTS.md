# Notes for agents

Marktiny is a Markdown viewer for Linux: CachyOS, KDE Plasma and Wayland first. Everything in the repository is in English.

## Crates

| Crate | What it has |
| :--- | :--- |
| `marktiny-core` | Document model, search, palettes and settings. No drawing and no terminal. |
| `marktiny-render` | Layout and drawing on the processor, for the window. |
| `marktiny` | The terminal program. |
| `marktiny-gui` | The window, straight on Wayland with `smithay-client-toolkit`. |

The application id is `io.github.airvzxf.marktiny`. Never change it: the settings of the users hang from it.

## Checks

The same as `.github/workflows/ci.yml`:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
cargo build -p marktiny-gui && scripts/gui-smoke.sh   # needs kwin_wayland; it does not touch your desktop
```

## Rules

* A document can be hostile. Nothing in it is ever executed, and nothing is downloaded unless the user asks for it.
* No `unsafe`, `unwrap` or `expect`. Never cut text with `&text[a..b]` unless both ends are known to be character
  boundaries: use `get(..)`, `char_indices()` or bytes. A quote that starts with `—` already crashed a prototype.
* Draw and lay out only what is visible, in the document and in the table of contents, with a cache that has a limit.
* The position of the reader is a block and an offset inside it, never only pixels: it has to survive a resize, a zoom
  and a reload.
* In `marktiny-gui`, ask for the next frame only while something moves. A still window uses no processor.
* Commits and titles of pull requests follow Conventional Commits. A pull request is merged with a squash.
