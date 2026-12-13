//! The wallpaper: one background layer per output. Scenes are built off the main thread at
//! each output's real size; switching mode or wallpaper prints the new scene over the old
//! one. Frames are paced by the compositor's frame callbacks and only the cells that
//! changed are damaged.

use crate::ipc;
use crate::scene::{Mode, Printer, Scene, Style};
use anyhow::{anyhow, Context, Result};
use image::RgbImage;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{channel, EventLoop},
        calloop_wayland_source::WaylandSource,
        client::{
            globals::registry_queue_init,
            protocol::{wl_output, wl_shm, wl_surface},
            Connection, QueueHandle,
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Options {
    pub style: Style,
    pub wallpaper: Option<PathBuf>,
    pub mode: Option<Mode>,
    pub accent: u32,
    pub draw: Duration,
    /// How long a printed cell glows in the accent before settling.
    pub afterglow: Duration,
    /// Print the wallpaper at startup too, from black.
    pub intro: bool,
}

enum Msg {
    Cmd(String, mpsc::Sender<String>),
    Built { output: u32, gen: u64, w: u32, h: u32, scene: Result<Arc<Scene>, String> },
}

struct Screen {
    id: u32,
    output: wl_output::WlOutput,
    layer: LayerSurface,
    scale: i32,
    w: u32,
    h: u32,
    configured: bool,
    canvas: Vec<u32>,
    /// What the canvas shows (or is printing): (wallpaper generation, mode).
    shown: Option<(u64, Mode)>,
    /// Built scenes of the current generation and size, by mode.
    cache: [Option<Arc<Scene>>; 2],
    pending: [bool; 2],
    printer: Option<(Printer, Instant)>,
    buffers: Vec<Buffer>,
}

fn slot(m: Mode) -> usize {
    m as usize
}

/// The last decoded wallpaper, shared by the build threads.
type ImageCache = Arc<Mutex<Option<(PathBuf, Arc<RgbImage>)>>>;

struct App {
    registry: RegistryState,
    outputs: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    qh: QueueHandle<App>,
    tx: channel::Sender<Msg>,
    screens: Vec<Screen>,
    style: Arc<Style>,
    image: ImageCache,
    wallpaper: Option<PathBuf>,
    mode: Mode,
    gen: u64,
    accent: u32,
    draw: Duration,
    afterglow: Duration,
    intro: bool,
}

/// Appends a line to $XDG_STATE_HOME/glyphcast/log (the daemon usually has no terminal).
pub fn log(msg: &str) {
    use std::io::Write;
    let Some(p) = State::path().map(|p| p.with_file_name("log")) else { return };
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    // keep it small: start over past 256 KiB
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&p);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

pub fn run(opts: Options) -> Result<()> {
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
    let r = serve(opts);
    if let Err(e) = &r {
        log(&format!("exit: {e:#}"));
    }
    r
}

fn serve(opts: Options) -> Result<()> {
    let listener = ipc::listen()?;
    log(&format!("started (pid {})", std::process::id()));
    let saved = State::load();
    let conn = Connection::connect_to_env().context("no Wayland compositor")?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<App> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).map_err(|e| anyhow!("{e}"))?;

    let (tx, rx) = channel::channel::<Msg>();
    event_loop
        .handle()
        .insert_source(rx, |ev, _, app| {
            if let channel::Event::Msg(m) = ev {
                app.message(m);
            }
        })
        .map_err(|e| anyhow!("{e}"))?;
    let ipc_tx = tx.clone();
    ipc::serve(listener, move |line| {
        let (rtx, rrx) = mpsc::channel();
        if ipc_tx.send(Msg::Cmd(line, rtx)).is_err() {
            return "error: shutting down".into();
        }
        rrx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| "error: no answer".into())
    });

    let shm = Shm::bind(&globals, &qh).context("wl_shm not available")?;
    let pool = SlotPool::new(1920 * 1080 * 4 * 2, &shm)?;
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh).context("wl_compositor not available")?,
        layer_shell: LayerShell::bind(&globals, &qh).context("the compositor has no layer shell (wlr-layer-shell)")?,
        shm,
        pool,
        qh: qh.clone(),
        tx,
        screens: Vec::new(),
        style: Arc::new(opts.style),
        image: Arc::new(Mutex::new(None)),
        wallpaper: opts.wallpaper.or(saved.wallpaper),
        mode: opts.mode.or(saved.mode).unwrap_or(Mode::Ascii),
        gen: 0,
        accent: opts.accent,
        draw: opts.draw,
        afterglow: opts.afterglow,
        intro: opts.intro,
    };
    app.save();
    loop {
        event_loop.dispatch(None, &mut app)?;
    }
}

impl App {
    fn message(&mut self, m: Msg) {
        match m {
            Msg::Cmd(line, reply) => {
                let answer = self.command(&line).unwrap_or_else(|e| format!("error: {e}"));
                let _ = reply.send(answer);
            }
            Msg::Built { output, gen, w, h, scene } => {
                let Some(i) = self.screens.iter().position(|s| s.id == output) else { return };
                let s = &mut self.screens[i];
                if gen != self.gen || (w, h) != (s.w, s.h) {
                    return; // stale: the wallpaper or the size changed meanwhile
                }
                match scene {
                    Ok(scene) => {
                        let m = scene.mode;
                        s.pending[slot(m)] = false;
                        s.cache[slot(m)] = Some(scene);
                        if m == self.mode {
                            self.show(i);
                        }
                    }
                    Err(e) => log(&format!("build failed: {e}")),
                }
            }
        }
    }

    fn command(&mut self, line: &str) -> Result<String> {
        let (cmd, arg) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        match cmd {
            "set" => {
                let p = PathBuf::from(shellexpand(arg));
                if !p.is_file() {
                    return Err(anyhow!("not a file: {}", p.display()));
                }
                // the same one again (mi-shell syncs it on every load): nothing to print
                if self.wallpaper.as_ref() != Some(&p) {
                    self.wallpaper = Some(p);
                    self.reset();
                }
            }
            "toggle" => self.set_mode(self.mode.other()),
            "ascii" => self.set_mode(Mode::Ascii),
            "normal" => self.set_mode(Mode::Normal),
            "redraw" => {
                for s in &mut self.screens {
                    s.shown = Some((u64::MAX, self.mode)); // anything but the current: prints again
                }
                for i in 0..self.screens.len() {
                    self.show(i);
                }
            }
            "accent" => self.accent = parse_color(arg)?,
            "status" => {}
            "" => return Err(anyhow!("empty command")),
            other => return Err(anyhow!("unknown command: {other}")),
        }
        Ok(format!(
            "mode={} wallpaper={}",
            self.mode.name(),
            self.wallpaper.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        ))
    }

    fn set_mode(&mut self, m: Mode) {
        if m != self.mode {
            self.mode = m;
            self.save();
            for i in 0..self.screens.len() {
                self.show(i);
            }
        }
    }

    /// New wallpaper: forget every built scene and print it.
    fn reset(&mut self) {
        self.gen += 1;
        *self.image.lock().unwrap() = None;
        for s in &mut self.screens {
            s.cache = [None, None];
            s.pending = [false, false];
        }
        self.save();
        for i in 0..self.screens.len() {
            self.show(i);
        }
    }

    fn save(&self) {
        State { wallpaper: self.wallpaper.clone(), mode: Some(self.mode) }.save();
    }

    /// Brings screen `i` to the current (wallpaper, mode): prints it if built, else builds it.
    fn show(&mut self, i: usize) {
        let (gen, mode, accent, intro) = (self.gen, self.mode, self.accent, self.intro);
        let afterglow = self.afterglow.as_secs_f32() / self.draw.as_secs_f32().max(1e-3);
        let s = &mut self.screens[i];
        if !s.configured || self.wallpaper.is_none() || s.shown == Some((gen, mode)) {
            return;
        }
        let Some(scene) = s.cache[slot(mode)].clone() else {
            self.build(i, mode);
            return;
        };
        let first = s.shown.is_none();
        s.shown = Some((gen, mode));
        // a print in progress is finished at once: the new one starts from a whole picture
        if let Some((mut p, _)) = s.printer.take() {
            p.finish(&mut s.canvas);
        }
        let mut p = Printer::new(scene, accent, afterglow);
        if first && !intro {
            p.finish(&mut s.canvas);
        } else {
            // at startup (intro) it prints itself from black
            s.printer = Some((p, Instant::now()));
        }
        self.draw(i);
        // switching back should be instant: build the other mode while idle
        self.build(i, mode.other());
    }

    fn build(&mut self, i: usize, mode: Mode) {
        let s = &mut self.screens[i];
        if s.cache[slot(mode)].is_some() || s.pending[slot(mode)] {
            return;
        }
        let Some(path) = self.wallpaper.clone() else { return };
        s.pending[slot(mode)] = true;
        let (id, w, h, scale, gen) = (s.id, s.w, s.h, s.scale as f32, self.gen);
        let (tx, style, image) = (self.tx.clone(), self.style.clone(), self.image.clone());
        std::thread::spawn(move || {
            let scene = load(&image, &path)
                .and_then(|img| Scene::build(&img, mode, w, h, scale, &style))
                .map(Arc::new)
                .map_err(|e| format!("{}: {e}", path.display()));
            let _ = tx.send(Msg::Built { output: id, gen, w, h, scene });
        });
    }

    /// Advances the print (if any) and presents the canvas.
    fn draw(&mut self, i: usize) {
        let draw = self.draw;
        let s = &mut self.screens[i];
        if !s.configured {
            return;
        }
        let mut dmg = Some(crate::scene::Rect { x0: 0, y0: 0, x1: s.w, y1: s.h });
        let mut more = false;
        if let Some((p, start)) = &mut s.printer {
            let t = start.elapsed().as_secs_f32() / draw.as_secs_f32().max(1e-3);
            dmg = p.step(&mut s.canvas, t);
            more = !p.finished();
            if !more {
                s.printer = None;
            }
        }
        // a free buffer (the compositor may still hold the last ones), or a new one
        let stride = s.w as i32 * 4;
        let free = s.buffers.iter().position(|b| self.pool.canvas(b).is_some());
        let buf = match free {
            Some(k) => s.buffers.swap_remove(k),
            None => match self.pool.create_buffer(s.w as i32, s.h as i32, stride, wl_shm::Format::Xrgb8888) {
                Ok((b, _)) => b,
                Err(e) => return log(&format!("no buffer: {e}")),
            },
        };
        if let Some(bytes) = self.pool.canvas(&buf) {
            for (dst, px) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&s.canvas) {
                dst.copy_from_slice(&px.to_le_bytes());
            }
        }
        let surf = s.layer.wl_surface();
        if let Some(r) = dmg {
            surf.damage_buffer(r.x0 as i32, r.y0 as i32, (r.x1 - r.x0) as i32, (r.y1 - r.y0) as i32);
        }
        if more {
            surf.frame(&self.qh, FrameCallbackData(surf.clone()));
        }
        let _ = buf.attach_to(surf);
        s.layer.commit();
        // free buffers are reused, so this stays at two or three
        s.buffers.push(buf);
    }
}

fn load(cache: &ImageCache, path: &PathBuf) -> Result<Arc<RgbImage>> {
    let mut c = cache.lock().unwrap();
    if let Some((p, img)) = c.as_ref() {
        if p == path {
            return Ok(img.clone());
        }
    }
    let img = Arc::new(image::open(path)?.to_rgb8());
    *c = Some((path.clone(), img.clone()));
    Ok(img)
}

pub fn parse_color(s: &str) -> Result<u32> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return Err(anyhow!("expected #rrggbb, got {s}"));
    }
    Ok(u32::from_str_radix(h, 16)?)
}

fn shellexpand(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => p.to_string(),
    }
}

/// Last wallpaper and mode, in $XDG_STATE_HOME/glyphcast/state.
struct State {
    wallpaper: Option<PathBuf>,
    mode: Option<Mode>,
}

impl State {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("glyphcast/state"))
    }

    fn load() -> Self {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).map(str::to_string);
        State {
            wallpaper: get("wallpaper=").filter(|s| !s.is_empty()).map(PathBuf::from),
            mode: get("mode=").and_then(|m| match m.as_str() {
                "normal" => Some(Mode::Normal),
                "ascii" => Some(Mode::Ascii),
                _ => None,
            }),
        }
    }

    fn save(&self) {
        let Some(p) = Self::path() else { return };
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let text = format!(
            "mode={}\nwallpaper={}\n",
            self.mode.unwrap_or(Mode::Ascii).name(),
            self.wallpaper.as_ref().map(|w| w.display().to_string()).unwrap_or_default()
        );
        let _ = std::fs::write(p, text);
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, factor: i32) {
        if let Some(s) = self.screens.iter_mut().find(|s| s.layer.wl_surface() == surface) {
            if s.scale != factor {
                s.scale = factor;
                s.layer.wl_surface().set_buffer_scale(factor);
            }
        }
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: u32) {
        if let Some(i) = self.screens.iter().position(|s| s.layer.wl_surface() == surface) {
            self.draw(i);
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let Some(info) = self.outputs.info(&output) else { return };
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(qh, surface, Layer::Background, Some("glyphcast"), Some(&output));
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(0, 0);
        layer.wl_surface().set_buffer_scale(info.scale_factor);
        layer.commit();
        self.screens.push(Screen {
            id: info.id,
            output,
            layer,
            scale: info.scale_factor,
            w: 0,
            h: 0,
            configured: false,
            canvas: Vec::new(),
            shown: None,
            cache: [None, None],
            pending: [false, false],
            printer: None,
            buffers: Vec::new(),
        });
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.screens.retain(|s| s.output != output);
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.screens.retain(|s| &s.layer != layer);
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface, cfg: LayerSurfaceConfigure, _: u32) {
        let Some(i) = self.screens.iter().position(|s| &s.layer == layer) else { return };
        let s = &mut self.screens[i];
        let (w, h) = (cfg.new_size.0.max(1) * s.scale as u32, cfg.new_size.1.max(1) * s.scale as u32);
        let resized = (w, h) != (s.w, s.h);
        if resized {
            (s.w, s.h) = (w, h);
            s.canvas = vec![0; (w * h) as usize];
            s.cache = [None, None];
            s.pending = [false, false];
            s.printer = None;
            s.buffers.clear();
            s.shown = None;
        }
        let first = !s.configured;
        s.configured = true;
        if first || resized {
            self.draw(i); // black until the scene is built
            self.show(i);
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(App);

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

smithay_client_toolkit::delegate_dispatch2!(App);
