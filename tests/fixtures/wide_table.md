# Wide table

A table with more columns than the window can show on one line, so that its cells have to wrap.

| # | Name | Language | Rendering | Text layout | Startup time | Memory in use | Size on disk | Strong points | Weak points | Verdict |
| ---: | :--- | :---: | :--- | :--- | ---: | ---: | ---: | :--- | :--- | :---: |
| 1 | Viewer with a browser engine | C++ | Hardware accelerated web page | The one of the browser, with every script in the world | 900 ms | 310 MiB | 180 MiB | Complete HTML and CSS, familiar tools, printing and selection come for free | Slow to start, heavy in memory and it needs updates every few weeks | No |
| 2 | Viewer with a native toolkit | C++ and QML | Scene graph on the graphics card | Shaping of the toolkit, good with mixed scripts | 420 ms | 140 MiB | 35 MiB | Looks like the rest of the desktop and has accessibility support | Long documents need a model made by hand, and the packages are big | Maybe |
| 3 | Viewer that draws on the processor | Rust | Shared memory buffers, without a graphics card | Pure Rust shaping with a cache for each block | 150 ms | 40 MiB | 9 MiB | Starts at once, scrolls smoothly and uses nothing when it is idle | Everything has to be drawn by hand, from the scroll bar to the selection | **Yes** |
| 4 | Viewer with an immediate mode interface | Rust | Triangles on the graphics card, again in every frame | Simple shaping, without real bold text | 180 ms | 120 MiB | 9 MiB | Quick to write and easy to change | The graphics driver alone takes most of the memory | No |
| 5 | Viewer for the terminal | Rust | Text with escape sequences | The one of the terminal | 2 ms | 14 MiB | 1 MiB | Works over a remote connection and inside a pipe | Images depend on the terminal, and there is one font size for everything | **Yes** |

End of the table.
