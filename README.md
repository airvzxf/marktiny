# Marktiny

A small and fast Markdown viewer for Linux, in two programs:

* `marktiny` shows a document in the terminal.
* `marktiny-gui` opens it in a window on Wayland, or in a floating panel with `--quicklook`.

It is written in Rust and draws on the processor, without a browser engine and without a graphics card.

> [!WARNING]
> Work in progress: there is no release yet. Do not open documents that you do not trust: their escape sequences still
> reach the terminal. Some documents with nested lists or reference links are shown wrong.

## Build it

You need Rust 1.89 or newer and the development files of `libxkbcommon`.

```bash
cargo build --release
target/release/marktiny README.md
target/release/marktiny-gui README.md
```

Both programs list their options with `--help`.

## License

[AGPL-3.0-or-later](LICENSE).
