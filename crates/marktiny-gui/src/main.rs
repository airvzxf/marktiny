//! 100% Native Wayland client built directly on `smithay-client-toolkit 0.20.0`.
//!
//! Features:
//! - Zero `winit`, zero OpenGL/Vulkan, 0 MiB VRAM (`wl_shm` CPU buffers via `SlotPool`).
//! - Dual Wayland surface mode: standard KDE Breeze SSD window (`xdg_toplevel`) OR centered
//!   floating QuickLook overlay (`--quicklook` via `zwlr_layer_shell_v1`).
//! - Native KDE Plasma 6 `wl_pointer` v8+ `AxisScroll::value120` + KWin VSync `wl_surface::frame`
//!   120Hz exponential smooth scrolling that settles to 0% idle CPU in `calloop`.

mod args;

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use arboard::Clipboard;
use marktiny_core::{
    BreezePalette, DocumentIndex, ViewerConfig, parse_block, plain_text_for_copy, search_document,
};
use marktiny_render::{
    CpuLayoutEngine, FrameLayout, HitAction, INSTANT_SEARCH_MAX_BYTES, ViewerState,
};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{BTN_LEFT, PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use tiny_skia::Pixmap;
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

use crate::args::{GuiArgs, help_text, parse_args};

enum ActiveSurface {
    Toplevel(Window),
    QuickLook(LayerSurface),
}

impl ActiveSurface {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Self::Toplevel(w) => w.wl_surface(),
            Self::QuickLook(l) => l.wl_surface(),
        }
    }

    fn commit(&self) {
        match self {
            Self::Toplevel(w) => w.commit(),
            Self::QuickLook(l) => l.commit(),
        }
    }
}

fn main() -> Result<()> {
    let startup_instant = Instant::now();
    let args = parse_args()?;
    if args.show_help {
        print!("{}", help_text());
        return Ok(());
    }

    let (index, doc_title) = load_initial_document(&args)?;

    let palette = BreezePalette::from_kdeglobals_or_default(args.dark_override);
    let config = ViewerConfig::load_or_default();
    let mut state = ViewerState::new(doc_title, palette, config, !index.toc().is_empty());
    state.quicklook_mode = args.quicklook;
    if args.no_toc {
        state.show_toc = false;
    }
    if let Some(block_idx) = args.jump_block {
        state.jump_to_block(block_idx, index.block_count());
    }
    let mut engine = CpuLayoutEngine::new();

    if let Some(ref png_path) = args.render_png {
        let layout = engine
            .render_to_png(&index, &mut state, args.width, args.height, 1.0, png_path)
            .with_context(|| format!("failed to render PNG to '{}'", png_path.display()))?;
        println!(
            "RENDERED_PNG={} SIZE={}x{} QUICKLOOK={} VISIBLE_BLOCKS={}..{}",
            png_path.display(),
            args.width,
            args.height,
            args.quicklook,
            layout.visible_blocks.start,
            layout.visible_blocks.end
        );
        return Ok(());
    }

    // Native Wayland connection via smithay-client-toolkit 0.20 + calloop.
    let conn =
        Connection::connect_to_env().context("failed to connect to Wayland display server")?;
    let (globals, event_queue) =
        registry_queue_init(&conn).context("failed to initialize Wayland registry")?;
    let qh = event_queue.handle();

    let mut event_loop: EventLoop<WaylandViewer> =
        EventLoop::try_new().context("failed to create calloop event loop")?;
    let loop_handle = event_loop.handle();

    WaylandSource::new(conn.clone(), event_queue)
        .insert(loop_handle.clone())
        .map_err(|err| anyhow::anyhow!("failed to insert WaylandSource: {err}"))?;

    let compositor =
        CompositorState::bind(&globals, &qh).context("wl_compositor global not available")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm global not available")?;
    let surface = compositor.create_surface(&qh);

    let active_surface = if args.quicklook {
        let layer_shell = LayerShell::bind(&globals, &qh).context(
            "zwlr_layer_shell_v1 global not available on this Wayland compositor (needed for --quicklook)",
        )?;
        let layer = layer_shell.create_layer_surface(
            &qh,
            surface,
            Layer::Overlay,
            Some("marktiny-quicklook"),
            None,
        );
        // No edges anchored -> KDE KWin centers the floating QuickLook overlay!
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.set_size(args.width, args.height);
        layer.commit();
        ActiveSurface::QuickLook(layer)
    } else {
        let xdg_shell =
            XdgShell::bind(&globals, &qh).context("xdg_wm_base global not available")?;
        let window = xdg_shell.create_window(surface, WindowDecorations::RequestServer, &qh);
        window.set_title(format!("{} — Marktiny", state.doc_title));
        window.set_app_id("io.github.airvzxf.marktiny");
        window.set_min_size(Some((420, 300)));
        window.commit();
        ActiveSurface::Toplevel(window)
    };

    let init_pool_bytes = (args.width as usize) * (args.height as usize) * 4;
    let pool = SlotPool::new(init_pool_bytes.max(64 * 1024), &shm)
        .context("failed to create wl_shm SlotPool")?;

    let mut viewer = WaylandViewer {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        loop_handle,
        qh: qh.clone(),
        surface: active_surface,
        pool,
        pixmap: None,

        args_path: args.path.clone(),
        bench_first_frame: args.bench_first_frame,
        startup_instant,
        bench_reported: false,
        exit: false,
        configured: false,
        frame_callback_pending: false,
        needs_redraw: false,

        logical_width: args.width,
        logical_height: args.height,
        scale_factor: 1,

        index,
        state,
        engine,
        last_layout: None,

        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        cursor_pos: None,
        dragging_scrollbar: false,
        clipboard: None,
        last_frame_instant: Instant::now(),
    };

    while !viewer.exit {
        event_loop
            .dispatch(None, &mut viewer)
            .context("calloop dispatch error")?;
        if viewer.needs_redraw && viewer.configured && !viewer.frame_callback_pending {
            let qh_clone = viewer.qh.clone();
            viewer.draw(&qh_clone);
        }
    }

    Ok(())
}

fn load_initial_document(args: &GuiArgs) -> Result<(DocumentIndex, String)> {
    let Some(path) = args.path.as_deref() else {
        let empty = DocumentIndex::from_bytes(Vec::new()).context("empty document init failed")?;
        return Ok((empty, String::from("(untitled)")));
    };
    let index = DocumentIndex::from_path(path)
        .with_context(|| format!("failed to load '{}'", path.display()))?;
    let title = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    Ok((index, title))
}

struct WaylandViewer {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    loop_handle: LoopHandle<'static, Self>,
    qh: QueueHandle<Self>,
    surface: ActiveSurface,
    pool: SlotPool,
    pixmap: Option<Pixmap>,

    args_path: Option<PathBuf>,
    bench_first_frame: bool,
    startup_instant: Instant,
    bench_reported: bool,
    exit: bool,
    configured: bool,
    frame_callback_pending: bool,
    needs_redraw: bool,

    logical_width: u32,
    logical_height: u32,
    scale_factor: i32,

    index: DocumentIndex,
    state: ViewerState,
    engine: CpuLayoutEngine,
    last_layout: Option<FrameLayout>,

    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    cursor_pos: Option<(f32, f32)>,
    dragging_scrollbar: bool,
    clipboard: Option<Clipboard>,
    last_frame_instant: Instant,
}

impl WaylandViewer {
    fn physical_size(&self) -> (u32, u32, f32) {
        let s = self.scale_factor.max(1) as u32;
        (
            self.logical_width.max(1) * s,
            self.logical_height.max(1) * s,
            s as f32,
        )
    }

    fn schedule_redraw(&mut self) {
        self.needs_redraw = true;
    }

    fn copy_block_to_clipboard(&mut self, block_index: usize, label: &str) {
        let Some(slice) = self.index.slice_str(block_index) else {
            return;
        };
        let parsed = parse_block(slice);
        let text = plain_text_for_copy(&parsed);
        if text.is_empty() {
            self.state.status_toast = Some(String::from("Block is empty"));
            return;
        }
        if self.clipboard.is_none() {
            self.clipboard = Clipboard::new().ok();
        }
        if let Some(ref mut cb) = self.clipboard {
            match cb.set_text(text) {
                Ok(()) => {
                    self.state.status_toast = Some(format!("Copied {label} to clipboard"));
                }
                Err(err) => {
                    self.state.status_toast = Some(format!("Clipboard unavailable: {err}"));
                }
            }
        } else {
            self.state.status_toast = Some(String::from("Clipboard unavailable"));
        }
    }

    fn reload_from_disk(&mut self) {
        let Some(ref path) = self.args_path else {
            self.state.status_toast = Some(String::from("No file to reload"));
            return;
        };
        match DocumentIndex::from_path(path) {
            Ok(new_index) => {
                let keep_block = self.state.anchor.block_index;
                self.index = new_index;
                self.engine.clear_cache();
                self.state.clamp_anchor(self.index.block_count());
                self.state.pending_jump_block =
                    Some(keep_block.min(self.index.block_count().saturating_sub(1)));
                if !self.state.search_query.trim().is_empty() && !self.state.search_pending_enter {
                    self.execute_search(false);
                }
                self.state.status_toast = Some(String::from("Reloaded from disk"));
            }
            Err(err) => {
                self.state.status_toast = Some(format!("Reload failed: {err}"));
            }
        }
    }

    fn execute_search(&mut self, jump_to_first: bool) {
        self.state.search_pending_enter = false;
        self.state.search_hits = search_document(&self.index, &self.state.search_query);
        if let Some(first) = self.state.search_hits.first().copied() {
            self.state.active_hit = Some(0);
            if jump_to_first {
                self.state
                    .jump_to_block(first.block_index, self.index.block_count());
            }
        } else {
            self.state.active_hit = None;
        }
    }

    fn step_search(&mut self, forward: bool) {
        let len = self.state.search_hits.len();
        if len == 0 {
            return;
        }
        let next = match self.state.active_hit {
            None => 0,
            Some(cur) if forward => (cur + 1) % len,
            Some(0) => len - 1,
            Some(cur) => cur - 1,
        };
        self.state.active_hit = Some(next);
        if let Some(hit) = self.state.search_hits.get(next) {
            self.state
                .jump_to_block(hit.block_index, self.index.block_count());
        }
    }

    fn on_search_query_edited(&mut self) {
        if self.state.search_query.trim().is_empty() {
            self.state.search_hits.clear();
            self.state.active_hit = None;
            self.state.search_pending_enter = false;
            return;
        }
        if self.index.byte_len() <= INSTANT_SEARCH_MAX_BYTES {
            self.execute_search(true);
        } else {
            self.state.search_pending_enter = true;
        }
    }

    fn handle_key(&mut self, event: KeyEvent) {
        if self.modifiers.ctrl && (event.keysym == Keysym::c || event.keysym == Keysym::C) {
            let target = self
                .state
                .selected_block
                .unwrap_or(self.state.anchor.block_index);
            self.copy_block_to_clipboard(target, "block");
            self.schedule_redraw();
            return;
        }

        if self.state.search_open {
            match event.keysym {
                Keysym::Escape => {
                    self.state.search_open = false;
                    self.state.search_pending_enter = false;
                    self.schedule_redraw();
                }
                Keysym::Return | Keysym::KP_Enter => {
                    if self.state.search_pending_enter || self.state.search_hits.is_empty() {
                        self.execute_search(true);
                    } else {
                        self.step_search(!self.modifiers.shift);
                    }
                    self.schedule_redraw();
                }
                Keysym::BackSpace => {
                    self.state.search_query.pop();
                    self.on_search_query_edited();
                    self.schedule_redraw();
                }
                _ => {
                    if !self.modifiers.ctrl
                        && !self.modifiers.alt
                        && let Some(ref utf8) = event.utf8
                    {
                        let printable: String = utf8.chars().filter(|c| !c.is_control()).collect();
                        if !printable.is_empty() {
                            self.state.search_query.push_str(&printable);
                            self.on_search_query_edited();
                            self.schedule_redraw();
                        }
                    }
                }
            }
            return;
        }

        let (vp_w, vp_h, scale) = self.physical_size();
        let line_step = 72.0 * scale;
        let page_step = (vp_h as f32 * 0.85).max(160.0);

        match event.keysym {
            Keysym::Escape if self.state.quicklook_mode => {
                self.exit = true;
            }
            Keysym::space if self.state.quicklook_mode => {
                self.exit = true;
            }
            Keysym::q | Keysym::Q => {
                self.exit = true;
            }
            Keysym::Down | Keysym::j => {
                self.engine.scroll_by_pixels(
                    &self.index,
                    &mut self.state,
                    line_step,
                    vp_w,
                    vp_h,
                    scale,
                );
                self.schedule_redraw();
            }
            Keysym::Up | Keysym::k => {
                self.engine.scroll_by_pixels(
                    &self.index,
                    &mut self.state,
                    -line_step,
                    vp_w,
                    vp_h,
                    scale,
                );
                self.schedule_redraw();
            }
            Keysym::Page_Down | Keysym::space => {
                self.engine.scroll_by_pixels(
                    &self.index,
                    &mut self.state,
                    page_step,
                    vp_w,
                    vp_h,
                    scale,
                );
                self.schedule_redraw();
            }
            Keysym::Page_Up => {
                self.engine.scroll_by_pixels(
                    &self.index,
                    &mut self.state,
                    -page_step,
                    vp_w,
                    vp_h,
                    scale,
                );
                self.schedule_redraw();
            }
            Keysym::Home | Keysym::g => {
                self.state.jump_to_block(0, self.index.block_count());
                self.schedule_redraw();
            }
            Keysym::End | Keysym::G => {
                self.engine.scroll_to_fraction(
                    &self.index,
                    &mut self.state,
                    1.0,
                    vp_w,
                    vp_h,
                    scale,
                );
                self.schedule_redraw();
            }
            Keysym::t | Keysym::T => {
                self.state.show_toc = !self.state.show_toc;
                self.schedule_redraw();
            }
            Keysym::d | Keysym::D => {
                self.state.palette = if self.state.palette.is_dark {
                    BreezePalette::breeze_light()
                } else {
                    BreezePalette::breeze_dark()
                };
                self.state.status_toast = Some(if self.state.palette.is_dark {
                    String::from("Switched to Breeze Dark")
                } else {
                    String::from("Switched to Breeze Light")
                });
                self.schedule_redraw();
            }
            Keysym::plus | Keysym::equal | Keysym::KP_Add => {
                self.state.zoom_in();
                self.schedule_redraw();
            }
            Keysym::minus | Keysym::KP_Subtract => {
                self.state.zoom_out();
                self.schedule_redraw();
            }
            Keysym::_0 | Keysym::KP_0 => {
                self.state.zoom_reset();
                self.schedule_redraw();
            }
            Keysym::r | Keysym::R => {
                self.reload_from_disk();
                self.schedule_redraw();
            }
            Keysym::y | Keysym::Y => {
                let target = self
                    .state
                    .selected_block
                    .unwrap_or(self.state.anchor.block_index);
                self.copy_block_to_clipboard(target, "block");
                self.schedule_redraw();
            }
            Keysym::slash => {
                self.state.search_open = true;
                self.state.status_toast = None;
                self.schedule_redraw();
            }
            Keysym::n => {
                self.step_search(true);
                self.schedule_redraw();
            }
            Keysym::N => {
                self.step_search(false);
                self.schedule_redraw();
            }
            _ => {}
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        self.needs_redraw = false;
        let (width, height, scale) = self.physical_size();
        if width == 0 || height == 0 {
            return;
        }

        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_frame_instant)
            .as_secs_f32();
        self.last_frame_instant = now;
        let still_animating = self.state.step_smooth_scroll(dt);

        let needs_alloc = match self.pixmap {
            Some(ref pm) => pm.width() != width || pm.height() != height,
            None => true,
        };
        if needs_alloc {
            self.pixmap = Pixmap::new(width, height);
        }
        let Some(ref mut pixmap) = self.pixmap else {
            return;
        };

        match self
            .engine
            .render_frame(pixmap, &self.index, &mut self.state, scale)
        {
            Ok(layout) => self.last_layout = Some(layout),
            Err(_) => return,
        }

        let stride = (width as i32) * 4;
        let Ok((buffer, canvas)) = self.pool.create_buffer(
            width as i32,
            height as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) else {
            return;
        };

        // Little-endian Wayland ARGB8888 is [B, G, R, A] in memory.
        for (dst, src) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixmap.pixels())
        {
            dst[0] = src.blue();
            dst[1] = src.green();
            dst[2] = src.red();
            dst[3] = 255;
        }

        let wl_surf = self.surface.wl_surface();
        wl_surf.set_buffer_scale(self.scale_factor.max(1));
        wl_surf.damage_buffer(0, 0, width as i32, height as i32);

        // Request VSync callback ONLY while smooth scroll is animating -> 0% idle CPU!
        if still_animating {
            wl_surf.frame(qh, wl_surf.clone());
            self.frame_callback_pending = true;
        } else {
            self.frame_callback_pending = false;
        }

        if buffer.attach_to(wl_surf).is_ok() {
            self.surface.commit();
        }

        if self.bench_first_frame && !self.bench_reported {
            let elapsed_ms = self.startup_instant.elapsed().as_secs_f64() * 1000.0;
            println!(
                "BENCH_FIRST_FRAME_MS={elapsed_ms:.2} BLOCKS={} MODE={}",
                self.index.block_count(),
                if self.state.quicklook_mode {
                    "quicklook"
                } else {
                    "window"
                }
            );
            self.bench_reported = true;
            self.exit = true;
        }
    }
}

impl CompositorHandler for WaylandViewer {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        self.scale_factor = new_factor.max(1);
        if self.configured {
            self.draw(qh);
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        self.frame_callback_pending = false;
        if self.configured && (self.needs_redraw || self.state.is_animating_scroll()) {
            self.draw(qh);
        }
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for WaylandViewer {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for WaylandViewer {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        if let Some(w) = configure.new_size.0 {
            self.logical_width = w.get();
        }
        if let Some(h) = configure.new_size.1 {
            self.logical_height = h.get();
        }
        self.configured = true;
        self.draw(qh);
    }
}

impl LayerShellHandler for WaylandViewer {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if configure.new_size.0 > 0 {
            self.logical_width = configure.new_size.0;
        }
        if configure.new_size.1 > 0 {
            self.logical_height = configure.new_size.1;
        }
        self.configured = true;
        self.draw(qh);
    }
}

impl SeatHandler for WaylandViewer {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && self.keyboard.is_none()
            && let Ok(kbd) = self.seat_state.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.loop_handle.clone(),
                Box::new(|state, _wl_kbd, event| {
                    state.handle_key(event);
                }),
            )
        {
            self.keyboard = Some(kbd);
        }

        if capability == Capability::Pointer
            && self.pointer.is_none()
            && let Ok(ptr) = self.seat_state.get_pointer(qh, &seat)
        {
            self.pointer = Some(ptr);
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(kbd) = self.keyboard.take()
        {
            kbd.release();
        }
        if capability == Capability::Pointer
            && let Some(ptr) = self.pointer.take()
        {
            ptr.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for WaylandViewer {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.handle_key(event);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.handle_key(event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for WaylandViewer {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let (vp_w, vp_h, scale) = self.physical_size();
        for event in events {
            if &event.surface != self.surface.wl_surface() {
                continue;
            }
            let px = (event.position.0 as f32) * scale;
            let py = (event.position.1 as f32) * scale;

            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.cursor_pos = Some((px, py));
                }
                PointerEventKind::Leave { .. } => {
                    self.cursor_pos = None;
                }
                PointerEventKind::Motion { .. } => {
                    self.cursor_pos = Some((px, py));
                    if self.dragging_scrollbar
                        && let Some(ref layout) = self.last_layout
                        && let Some(frac) = layout.scrollbar_fraction_for_y(py)
                    {
                        self.engine.scroll_to_fraction(
                            &self.index,
                            &mut self.state,
                            frac,
                            vp_w,
                            vp_h,
                            scale,
                        );
                        self.schedule_redraw();
                    }
                }
                PointerEventKind::Press { button, .. } if button == BTN_LEFT => {
                    self.cursor_pos = Some((px, py));
                    if let Some(act) = self.last_layout.as_ref().and_then(|l| l.hit_test(px, py)) {
                        match act {
                            HitAction::JumpToBlock(idx) => {
                                self.state.jump_to_block(idx, self.index.block_count());
                                self.state.status_toast = None;
                            }
                            HitAction::CopyCodeBlock(idx) => {
                                self.state.selected_block = Some(idx);
                                self.copy_block_to_clipboard(idx, "code block");
                            }
                            HitAction::SelectBlock(idx) => {
                                self.state.selected_block = Some(idx);
                                self.state.status_toast =
                                    Some(format!("Selected block #{} (press y to copy)", idx + 1));
                            }
                            HitAction::ScrollbarFraction(frac) => {
                                self.dragging_scrollbar = true;
                                self.engine.scroll_to_fraction(
                                    &self.index,
                                    &mut self.state,
                                    frac,
                                    vp_w,
                                    vp_h,
                                    scale,
                                );
                            }
                        }
                        self.schedule_redraw();
                    }
                }
                PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                    self.dragging_scrollbar = false;
                }
                PointerEventKind::Axis { vertical, .. } => {
                    // Native Wayland wl_pointer v8+ axis_value120 support!
                    // Positive vertical axis in Wayland = scroll down (towards user).
                    let dy = if vertical.value120 != 0 {
                        (vertical.value120 as f32 / 120.0) * 88.0 * scale
                    } else if vertical.discrete != 0 {
                        (vertical.discrete as f32) * 88.0 * scale
                    } else {
                        (vertical.absolute as f32) * 2.5 * scale
                    };
                    if dy.abs() < 0.1 {
                        continue;
                    }

                    // Route wheel to TOC only if pointer is inside TOC AND TOC overflows.
                    let route_to_toc = self.cursor_pos.is_some_and(|(cx, cy)| {
                        self.last_layout.as_ref().is_some_and(|l| {
                            l.toc_overflows && l.toc_rect.is_some_and(|r| r.contains(cx, cy))
                        })
                    });

                    if route_to_toc {
                        self.state.toc_follow_active = false;
                        if dy > 0.0 {
                            self.state.toc_scroll_row = self.state.toc_scroll_row.saturating_add(2);
                        } else {
                            self.state.toc_scroll_row = self.state.toc_scroll_row.saturating_sub(2);
                        }
                    } else {
                        self.engine.scroll_by_pixels(
                            &self.index,
                            &mut self.state,
                            dy,
                            vp_w,
                            vp_h,
                            scale,
                        );
                    }
                    self.schedule_redraw();
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for WaylandViewer {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_compositor!(WaylandViewer);
delegate_output!(WaylandViewer);
delegate_shm!(WaylandViewer);
delegate_seat!(WaylandViewer);
delegate_keyboard!(WaylandViewer);
delegate_pointer!(WaylandViewer);
delegate_xdg_shell!(WaylandViewer);
delegate_xdg_window!(WaylandViewer);
delegate_layer!(WaylandViewer);
delegate_registry!(WaylandViewer);

impl ProvidesRegistryState for WaylandViewer {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}
