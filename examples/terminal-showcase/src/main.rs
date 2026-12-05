use std::{
    collections::{HashMap, HashSet, VecDeque},
    env,
    error::Error,
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use fontdue::{Font, FontSettings, Metrics};
use image::RgbaImage;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use sysinfo::{Disks, Networks, ProcessesToUpdate, System};
use tilcayo::{
    Event, Frame, KeyCode, KeyEvent, KeyEventKind, Modifiers, Placement, Rect, Runtime,
    RuntimeConfig, TerminalFontInfo, TerminalSize,
};
use vt100::{Color, Parser, Screen};

const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 60);
const COMMANDS_BEFORE_DEMO: usize = 3;
const MAX_INTERACTIVE_TIME: Duration = Duration::from_secs(20);
const RUPTURE_START_SECONDS: f32 = 2.0;
const RUPTURE_DURATION_SECONDS: f32 = 3.0;
const SHATTER_PROGRESS: f32 = 0.52;
const FRAMEBUFFER_FREEZE_SECONDS: f32 =
    RUPTURE_START_SECONDS + RUPTURE_DURATION_SECONDS * SHATTER_PROGRESS;
// Duration used by the standalone canned-session compatibility mode. The
// main showcase now drives the same frames through a private in-memory VT.
const CANNED_REPLAY: Duration = Duration::from_secs(37);
const TRANSITION_SECONDS: f32 = 34.0;
const DEMO_START_SECONDS: f32 = 7.0;
const DEMO_FRAME_SECONDS: f32 = 0.125;
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/brand/lockup-dark.png");
const FALLBACK_FONT: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
const REPLAY_SOURCES: [(&str, &str); 3] = [
    ("src/runtime.rs", include_str!("../../../src/runtime.rs")),
    (
        "src/kitty/probe.rs",
        include_str!("../../../src/kitty/probe.rs"),
    ),
    (
        "examples/terminal-showcase/src/main.rs",
        include_str!("main.rs"),
    ),
];
fn main() -> Result<(), Box<dyn Error>> {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    if arguments
        .iter()
        .any(|argument| argument == "--canned-session")
    {
        return run_canned_session();
    }
    let canned = arguments
        .iter()
        .any(|argument| argument == "--canned" || argument == "--directed");
    let mut runtime = Runtime::enter(RuntimeConfig::default())?;
    let result = run(&mut runtime, canned);
    let shutdown = runtime.shutdown();
    result?;
    shutdown?;
    Ok(())
}

fn run(runtime: &mut Runtime, canned: bool) -> Result<(), Box<dyn Error>> {
    let capabilities = runtime.capabilities();
    let terminal_size = capabilities.size;
    runtime.set_placement(full_placement(terminal_size)?);
    let (rows, cols) = pty_dimensions(terminal_size);
    let mut terminal = LiveTerminal::spawn(rows, cols, canned)?;
    let logo = image::load_from_memory(LOGO_PNG)?.into_rgba8();
    let foreground = capabilities
        .colors
        .foreground()
        .map_or([216, 222, 218], |color| color.rgb());
    let background = capabilities
        .colors
        .background()
        .map_or([0, 0, 0], |color| color.rgb());
    let mut terminal_renderer = TerminalRenderer::new(&capabilities.font, foreground, background)?;

    let mut submitted_commands = 0_usize;
    let mut entry_terminal = None::<Vec<u8>>;
    let mut transition_started = None::<Instant>;
    let mut completed = false;
    let mut last_generation = u64::MAX;
    let mut serial = 0_u64;
    let mut ready = true;
    let mut redraw = true;
    let mut next_frame = Instant::now();
    let mut canvas = Canvas::for_terminal(terminal_size);
    let mut terminal_pixels = vec![0_u8; canvas.pixels.len()];
    let mut demo_pixels = vec![0_u8; canvas.pixels.len()];
    let mut tunnel_map = TunnelMap::new(canvas.width, canvas.height);
    let mut demo_parser = Parser::new(rows, cols, 0);
    demo_parser.process(b"\x1b[?1049h\x1b[2J\x1b[?25l");
    let mut demo_metrics = None::<LiveMetrics>;
    let mut rendered_demo_frame = u64::MAX;
    let demo_deadline = Instant::now() + MAX_INTERACTIVE_TIME;

    loop {
        let now = Instant::now();
        if transition_started.is_none() && !completed && now >= demo_deadline {
            transition_started = Some(now);
            redraw = true;
        }
        let generation = terminal.generation();
        if generation != last_generation {
            last_generation = generation;
            redraw = true;
        }

        let animating = transition_started.is_some();
        if ready && redraw && now >= next_frame {
            let screen = terminal.snapshot();
            terminal_renderer.render(&mut terminal_pixels, canvas.width, canvas.height, &screen);
            if let Some(transition) = transition_started {
                let elapsed = now.duration_since(transition).as_secs_f32();
                if elapsed >= TRANSITION_SECONDS {
                    canvas.pixels.copy_from_slice(&terminal_pixels);
                    transition_started = None;
                    completed = true;
                    entry_terminal = None;
                } else {
                    // Let the real PTY remain visibly live through the glitch
                    // and knocking buildup. Freeze it only when the first
                    // shatter frame is about to break the glass plane.
                    if elapsed >= FRAMEBUFFER_FREEZE_SECONDS && entry_terminal.is_none() {
                        entry_terminal = Some(terminal_pixels.clone());
                    }
                    if elapsed >= DEMO_START_SECONDS {
                        let demo_frame =
                            ((elapsed - DEMO_START_SECONDS) / DEMO_FRAME_SECONDS) as u64;
                        if demo_frame != rendered_demo_frame {
                            let demo_metrics = demo_metrics.get_or_insert_with(LiveMetrics::new);
                            demo_metrics.refresh_if_due();
                            let (demo_rows, demo_cols) = demo_parser.screen().size();
                            let ansi = canned_scene_frame(
                                demo_frame,
                                usize::from(demo_cols),
                                usize::from(demo_rows),
                                &demo_metrics.snapshot,
                            );
                            demo_parser.process(ansi.as_bytes());
                            rendered_demo_frame = demo_frame;
                        }
                        terminal_renderer.render(
                            &mut demo_pixels,
                            canvas.width,
                            canvas.height,
                            demo_parser.screen(),
                        );
                    }
                    render_transition(
                        &mut canvas.pixels,
                        entry_terminal.as_deref().unwrap_or(&terminal_pixels),
                        &demo_pixels,
                        &terminal_pixels,
                        &tunnel_map,
                        canvas.width,
                        canvas.height,
                        &logo,
                        elapsed,
                    );
                }
            } else {
                canvas.pixels.copy_from_slice(&terminal_pixels);
            }

            serial = serial.wrapping_add(1).max(1);
            runtime
                .submit(Frame::rgb(
                    serial,
                    canvas.width,
                    canvas.height,
                    canvas.width as usize * 3,
                    Arc::<[u8]>::from(canvas.pixels.clone()),
                    vec![Rect::full(canvas.width, canvas.height)],
                )?)
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "runtime stopped"))?;
            ready = false;
            redraw = false;
            next_frame = now + FRAME_TIME;
        }

        let timeout = if animating {
            Some(next_frame.saturating_duration_since(Instant::now()))
        } else {
            Some(Duration::from_millis(50))
        };
        if runtime.wakeup().wait(timeout)? {
            runtime.wakeup().clear()?;
        }

        while let Some(event) = runtime.try_event()? {
            match event {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.code == KeyCode::Char(']') && key.modifiers.contains(Modifiers::CONTROL)
                    {
                        terminal.shutdown();
                        return Ok(());
                    }
                    if transition_started.is_some() && entry_terminal.is_some() {
                        // Once the glass breaks, keep the now-hidden session
                        // untouched while the private showcase VT owns the
                        // framebuffer. Input remains live during the knocks.
                        continue;
                    }
                    if let Some(bytes) = encode_key(key, &terminal.snapshot()) {
                        terminal.write(&bytes)?;
                    }
                    if key.code == KeyCode::Enter && transition_started.is_none() && !completed {
                        submitted_commands += 1;
                        if submitted_commands >= COMMANDS_BEFORE_DEMO {
                            transition_started = Some(Instant::now());
                            redraw = true;
                        }
                    }
                }
                Event::Paste(text) => {
                    if transition_started.is_some() && entry_terminal.is_some() {
                        continue;
                    }
                    let screen = terminal.snapshot();
                    if screen.bracketed_paste() {
                        terminal.write(b"\x1b[200~")?;
                        terminal.write(text.as_bytes())?;
                        terminal.write(b"\x1b[201~")?;
                    } else {
                        terminal.write(text.as_bytes())?;
                    }
                }
                Event::Resize(size) => {
                    runtime.set_placement(full_placement(size)?);
                    let (rows, cols) = pty_dimensions(size);
                    terminal.resize(rows, cols)?;
                    canvas = Canvas::for_terminal(size);
                    terminal_pixels.resize(canvas.pixels.len(), 0);
                    demo_pixels.resize(canvas.pixels.len(), 0);
                    demo_parser.screen_mut().set_size(rows, cols);
                    tunnel_map = TunnelMap::new(canvas.width, canvas.height);
                    rendered_demo_frame = u64::MAX;
                    terminal_renderer.clear_cache();
                    entry_terminal = None;
                    redraw = true;
                }
                _ => {}
            }
        }

        while runtime.take_completion().is_some() {
            ready = true;
        }
        if transition_started.is_some() && now >= next_frame {
            redraw = true;
        }
        if let Some(error) = runtime.output_error() {
            terminal.shutdown();
            return Err(error.into());
        }
        if runtime.is_stopped() {
            terminal.shutdown();
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "runtime stopped").into());
        }
        if !terminal.is_alive() {
            return Ok(());
        }
    }
}

struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn for_terminal(size: TerminalSize) -> Self {
        let width = u32::from(size.width_px.unwrap_or(size.columns.saturating_mul(8))).max(1);
        let height = u32::from(size.height_px.unwrap_or(size.rows.saturating_mul(16))).max(1);
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 3],
        }
    }
}

fn run_canned_session() -> Result<(), Box<dyn Error>> {
    let mut output = io::stdout().lock();
    run_source_replay(&mut output, CANNED_REPLAY)?;
    Ok(())
}

#[derive(Clone, Debug, Default)]
struct ProcessMetric {
    pid: u32,
    name: String,
    cpu: f32,
    memory: u64,
    state: String,
}

#[derive(Clone, Debug, Default)]
struct MetricsSnapshot {
    cpu: f32,
    cores: Vec<f32>,
    total_memory: u64,
    used_memory: u64,
    total_swap: u64,
    used_swap: u64,
    load: [f64; 3],
    network_receive_rate: f64,
    network_transmit_rate: f64,
    disk_read_rate: f64,
    disk_write_rate: f64,
    disk_total: u64,
    disk_used: u64,
    uptime: u64,
    processes: Vec<ProcessMetric>,
    cpu_history: Vec<f32>,
    memory_history: Vec<f32>,
    receive_history: Vec<f32>,
    transmit_history: Vec<f32>,
}

struct LiveMetrics {
    system: System,
    networks: Networks,
    disks: Disks,
    last_refresh: Instant,
    snapshot: MetricsSnapshot,
    cpu_history: VecDeque<f32>,
    memory_history: VecDeque<f32>,
    receive_history: VecDeque<f32>,
    transmit_history: VecDeque<f32>,
}

impl LiveMetrics {
    fn new() -> Self {
        let system = System::new_all();
        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();
        Self {
            system,
            networks,
            disks,
            last_refresh: Instant::now(),
            snapshot: MetricsSnapshot::default(),
            cpu_history: VecDeque::with_capacity(120),
            memory_history: VecDeque::with_capacity(120),
            receive_history: VecDeque::with_capacity(120),
            transmit_history: VecDeque::with_capacity(120),
        }
    }

    fn refresh_if_due(&mut self) {
        let elapsed = self.last_refresh.elapsed();
        if elapsed < Duration::from_millis(500) {
            return;
        }
        self.last_refresh = Instant::now();
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        self.networks.refresh(true);
        self.disks.refresh(true);

        let seconds = elapsed.as_secs_f64().max(0.001);
        let received = self
            .networks
            .values()
            .map(|network| network.received())
            .sum::<u64>() as f64
            / seconds;
        let transmitted = self
            .networks
            .values()
            .map(|network| network.transmitted())
            .sum::<u64>() as f64
            / seconds;
        let read = self
            .disks
            .iter()
            .map(|disk| disk.usage().read_bytes)
            .sum::<u64>() as f64
            / seconds;
        let written = self
            .disks
            .iter()
            .map(|disk| disk.usage().written_bytes)
            .sum::<u64>() as f64
            / seconds;
        let cpu = self.system.global_cpu_usage().clamp(0.0, 100.0);
        let memory_ratio = ratio(self.system.used_memory(), self.system.total_memory()) * 100.0;
        push_history(&mut self.cpu_history, cpu, 120);
        push_history(&mut self.memory_history, memory_ratio, 120);
        push_history(&mut self.receive_history, received as f32, 120);
        push_history(&mut self.transmit_history, transmitted as f32, 120);

        let mut processes = self
            .system
            .processes()
            .values()
            .map(|process| ProcessMetric {
                pid: process.pid().as_u32(),
                name: process
                    .name()
                    .to_string_lossy()
                    .chars()
                    .filter(|character| !character.is_control())
                    .collect(),
                cpu: process.cpu_usage(),
                memory: process.memory(),
                state: format!("{:?}", process.status()),
            })
            .collect::<Vec<_>>();
        processes.sort_by(|left, right| {
            right
                .cpu
                .total_cmp(&left.cpu)
                .then_with(|| right.memory.cmp(&left.memory))
        });

        let disk = self.disks.iter().max_by_key(|disk| disk.total_space());
        let load = System::load_average();
        self.snapshot = MetricsSnapshot {
            cpu,
            cores: self
                .system
                .cpus()
                .iter()
                .map(|cpu| cpu.cpu_usage().clamp(0.0, 100.0))
                .collect(),
            total_memory: self.system.total_memory(),
            used_memory: self.system.used_memory(),
            total_swap: self.system.total_swap(),
            used_swap: self.system.used_swap(),
            load: [load.one, load.five, load.fifteen],
            network_receive_rate: received,
            network_transmit_rate: transmitted,
            disk_read_rate: read,
            disk_write_rate: written,
            disk_total: disk.map_or(0, |disk| disk.total_space()),
            disk_used: disk.map_or(0, |disk| {
                disk.total_space().saturating_sub(disk.available_space())
            }),
            uptime: System::uptime(),
            processes,
            cpu_history: self.cpu_history.iter().copied().collect(),
            memory_history: self.memory_history.iter().copied().collect(),
            receive_history: self.receive_history.iter().copied().collect(),
            transmit_history: self.transmit_history.iter().copied().collect(),
        };
    }
}

fn push_history(history: &mut VecDeque<f32>, value: f32, capacity: usize) {
    if history.len() == capacity {
        history.pop_front();
    }
    history.push_back(value);
}

fn ratio(used: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        used as f32 / total as f32
    }
}

fn run_source_replay(output: &mut impl Write, duration: Duration) -> io::Result<()> {
    let width = env::var("TILCAYO_COLUMNS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(90)
        .max(20);
    let height = env::var("TILCAYO_ROWS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(28)
        .max(6);
    write!(output, "\x1b[?1049h\x1b[2J\x1b[?25l")?;
    output.flush()?;
    let started = Instant::now();
    let frame_time = Duration::from_millis(125);
    let mut metrics = LiveMetrics::new();
    let mut frame = 0_u64;
    while started.elapsed() < duration {
        metrics.refresh_if_due();
        output.write_all(canned_scene_frame(frame, width, height, &metrics.snapshot).as_bytes())?;
        output.flush()?;
        frame += 1;
        let deadline = started + frame_time.saturating_mul(frame as u32);
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    write!(output, "\x1b[0m\x1b[?25h\x1b[?1049l")?;
    output.flush()
}

fn canned_scene_frame(
    frame: u64,
    width: usize,
    height: usize,
    metrics: &MetricsSnapshot,
) -> String {
    // These frames use the private replay's clock, which starts when the
    // rotozoom begins at transition second 7. The reverse morph occupies the
    // final two seconds before the singularity approach starts at second 25.
    const MORPH_START: u64 = 56;
    const MORPH_FRAMES: u64 = 16;
    const MONITOR_END: u64 = 128;
    if frame < MORPH_START {
        source_replay_frame(frame, width, height)
    } else if frame < MORPH_START + MORPH_FRAMES {
        let progress = (frame - MORPH_START) as f32 / MORPH_FRAMES as f32;
        source_monitor_morph_frame(frame, width, height, metrics, progress)
    } else if frame < MONITOR_END {
        system_monitor_frame(frame, width, height, metrics)
    } else if frame < MONITOR_END + MORPH_FRAMES {
        let progress = 1.0 - (frame - MONITOR_END) as f32 / MORPH_FRAMES as f32;
        source_monitor_morph_frame(frame, width, height, metrics, progress)
    } else {
        source_replay_frame(frame, width, height)
    }
}

#[derive(Clone)]
struct MonitorLine {
    text: String,
    color: [u8; 3],
    inverse: bool,
}

impl MonitorLine {
    fn new(text: impl Into<String>, color: [u8; 3]) -> Self {
        Self {
            text: text.into(),
            color,
            inverse: false,
        }
    }

    fn inverse(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: [216, 222, 218],
            inverse: true,
        }
    }
}

fn system_monitor_frame(
    frame: u64,
    width: usize,
    height: usize,
    metrics: &MetricsSnapshot,
) -> String {
    use std::fmt::Write as _;

    let lines = system_monitor_lines(frame, width, height, metrics);
    let mut ansi = String::from("\x1b[H\x1b[0m");
    for (index, line) in lines.iter().enumerate() {
        let row = index + 1;
        if line.inverse {
            let _ = write!(
                ansi,
                "\x1b[{row};1H\x1b[7m{}\x1b[0m",
                fit_terminal_text(&line.text, width)
            );
        } else {
            let [red, green, blue] = line.color;
            let _ = write!(
                ansi,
                "\x1b[{row};1H\x1b[38;2;{red};{green};{blue}m{}\x1b[0m",
                fit_terminal_text(&line.text, width)
            );
        }
    }
    ansi
}

fn system_monitor_lines(
    frame: u64,
    width: usize,
    height: usize,
    metrics: &MetricsSnapshot,
) -> Vec<MonitorLine> {
    let mut lines = vec![MonitorLine::new("", [216, 222, 218]); height];
    if height == 0 {
        return lines;
    }
    let spinner = ["|", "/", "-", "\\"][(frame as usize) % 4];
    lines[0] = MonitorLine::inverse(format!(
        " TILCAYO LIVE SYSTEM MONITOR {spinner}  PID {:>6}  UPTIME {}  FRAME {frame:06} ",
        std::process::id(),
        format_duration(metrics.uptime)
    ));
    if height == 1 {
        return lines;
    }
    lines[1] = MonitorLine::new(
        format!(
            " LOAD  {:>5.2} {:>5.2} {:>5.2}   CPU {:>5.1}%   CORES {:>3}   PROCESSES {:>5}",
            metrics.load[0],
            metrics.load[1],
            metrics.load[2],
            metrics.cpu,
            metrics.cores.len(),
            metrics.processes.len()
        ),
        [242, 196, 109],
    );
    if height > 2 {
        let graph_width = width.saturating_sub(48).max(8);
        lines[2] = MonitorLine::new(
            format!(
                " CPU  {:>5.1}% [{}] {}",
                metrics.cpu,
                progress_bar(metrics.cpu / 100.0, 28),
                sparkline(&metrics.cpu_history, graph_width, Some(100.0))
            ),
            [98, 214, 255],
        );
    }
    if height > 3 {
        let memory_percent = ratio(metrics.used_memory, metrics.total_memory) * 100.0;
        let graph_width = width.saturating_sub(56).max(8);
        lines[3] = MonitorLine::new(
            format!(
                " MEM  {:>5.1}% {:>9} / {:>9} [{}] {}",
                memory_percent,
                format_bytes(metrics.used_memory as f64),
                format_bytes(metrics.total_memory as f64),
                progress_bar(memory_percent / 100.0, 20),
                sparkline(&metrics.memory_history, graph_width, Some(100.0))
            ),
            [155, 120, 255],
        );
    }
    if height > 4 {
        let swap_percent = ratio(metrics.used_swap, metrics.total_swap) * 100.0;
        let disk_percent = ratio(metrics.disk_used, metrics.disk_total) * 100.0;
        lines[4] = MonitorLine::new(
            format!(
                " SWAP {:>5.1}% {:>9} / {:>9}    DISK {:>5.1}% {:>9} / {:>9}",
                swap_percent,
                format_bytes(metrics.used_swap as f64),
                format_bytes(metrics.total_swap as f64),
                disk_percent,
                format_bytes(metrics.disk_used as f64),
                format_bytes(metrics.disk_total as f64),
            ),
            [255, 116, 168],
        );
    }
    if height > 5 {
        lines[5] = MonitorLine::new(
            format!(
                " NET  RX {:>10}/s {}  TX {:>10}/s {}",
                format_bytes(metrics.network_receive_rate),
                sparkline(&metrics.receive_history, 18, None),
                format_bytes(metrics.network_transmit_rate),
                sparkline(&metrics.transmit_history, 18, None),
            ),
            [92, 224, 160],
        );
    }
    if height > 6 {
        lines[6] = MonitorLine::new(
            format!(
                " DISK READ {:>10}/s   WRITE {:>10}/s",
                format_bytes(metrics.disk_read_rate),
                format_bytes(metrics.disk_write_rate),
            ),
            [255, 138, 76],
        );
    }

    let core_start = 8;
    let core_rows = metrics.cores.len().div_ceil(4).clamp(1, 4);
    for row in 0..core_rows {
        if core_start + row >= height.saturating_sub(2) {
            break;
        }
        let mut text = String::new();
        let cell_width = width / 4;
        for column in 0..4 {
            let core_index = row * 4 + column;
            if core_index >= metrics.cores.len() {
                break;
            }
            let usage = metrics.cores[core_index];
            let cell = format!(
                " C{core_index:02} {:>5.1}% [{}]",
                usage,
                progress_bar(usage / 100.0, cell_width.saturating_sub(15).max(4))
            );
            text.push_str(&fit_terminal_text(&cell, cell_width));
        }
        lines[core_start + row] = MonitorLine::new(text, [98, 214, 255]);
    }

    let process_header = (core_start + core_rows + 1).min(height.saturating_sub(2));
    lines[process_header] = MonitorLine::inverse(
        "    PID  PROCESS                         STATE           CPU      MEMORY    CPU ACTIVITY",
    );
    let process_start = process_header + 1;
    let process_rows = height.saturating_sub(process_start + 1);
    let name_width = width.saturating_sub(65).clamp(12, 36);
    for row in 0..process_rows {
        let Some(process) = metrics.processes.get(row) else {
            lines[process_start + row] = MonitorLine::new(
                format!(" {:06}  waiting for process sample...", frame + row as u64),
                [110, 120, 130],
            );
            continue;
        };
        let name = fit_terminal_text(&process.name, name_width);
        let state = fit_terminal_text(&process.state, 13);
        let cpu_ratio = (process.cpu / 100.0).clamp(0.0, 1.0);
        lines[process_start + row] = MonitorLine::new(
            format!(
                " {:>6}  {name}  {state}  {:>6.1}%  {:>9}  [{}]",
                process.pid,
                process.cpu,
                format_bytes(process.memory as f64),
                progress_bar(cpu_ratio, width.saturating_sub(name_width + 62).max(6)),
            ),
            if row % 2 == 0 {
                [216, 222, 218]
            } else {
                [160, 170, 178]
            },
        );
    }
    if height > 1 {
        lines[height - 1] = MonitorLine::inverse(format!(
            " LIVE HOST DATA  500ms SAMPLE  {}x{}  names only / no command arguments ",
            width, height
        ));
    }
    lines
}

fn source_monitor_morph_frame(
    frame: u64,
    width: usize,
    height: usize,
    metrics: &MetricsSnapshot,
    monitor_weight: f32,
) -> String {
    use std::fmt::Write as _;

    let monitor_weight = ease(monitor_weight);
    let monitor = system_monitor_lines(frame, width, height, metrics);
    let file_index = (frame / 140) as usize % REPLAY_SOURCES.len();
    let source_lines = REPLAY_SOURCES[file_index].1.lines().collect::<Vec<_>>();
    let offset = ((frame % 140) / 6) as usize;
    let mut ansi = String::from("\x1b[H\x1b[0m");
    for row in 0..height {
        let row_phase = ((row as f32 / height.max(1) as f32 - 0.5).abs() * 0.35).min(0.3);
        let weight = ((monitor_weight - row_phase) / (1.0 - row_phase)).clamp(0.0, 1.0);
        let source_width = (width as f32 * (1.0 - weight)) as usize;
        let source_index = (offset + row.saturating_sub(1)) % source_lines.len().max(1);
        let source = format!(
            " {:>5} {}",
            source_index + 1,
            source_lines.get(source_index).copied().unwrap_or("")
        );
        let mut text = fit_terminal_text(&source, source_width);
        let monitor_width = width.saturating_sub(source_width);
        if monitor_width > 0 {
            let monitor_text = monitor.get(row).map_or("", |line| line.text.as_str());
            let monitor_tail = monitor_text
                .chars()
                .rev()
                .take(monitor_width)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>();
            text.push_str(&fit_terminal_text(&monitor_tail, monitor_width));
        }
        let color = if weight > 0.6 {
            monitor.get(row).map_or([216, 222, 218], |line| line.color)
        } else {
            [98, 214, 255]
        };
        let [red, green, blue] = color;
        let terminal_row = row + 1;
        let _ = write!(
            ansi,
            "\x1b[{terminal_row};1H\x1b[38;2;{red};{green};{blue}m{text}\x1b[0m"
        );
    }
    ansi
}

fn progress_bar(value: f32, width: usize) -> String {
    let filled = (value.clamp(0.0, 1.0) * width as f32).round() as usize;
    (0..width)
        .map(|index| if index < filled { '#' } else { '-' })
        .collect()
}

fn sparkline(values: &[f32], width: usize, fixed_maximum: Option<f32>) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 {
        return String::new();
    }
    let start = values.len().saturating_sub(width);
    let visible = &values[start..];
    let maximum = fixed_maximum
        .unwrap_or_else(|| visible.iter().copied().fold(0.0_f32, f32::max))
        .max(0.001);
    let mut graph = String::with_capacity(width);
    graph.extend(std::iter::repeat_n(
        '▁',
        width.saturating_sub(visible.len()),
    ));
    for value in visible {
        let index =
            ((*value / maximum).clamp(0.0, 1.0) * (LEVELS.len() - 1) as f32).round() as usize;
        graph.push(LEVELS[index]);
    }
    graph
}

fn format_bytes(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes.max(0.0);
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0}{}", UNITS[unit])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds / 3_600 % 24;
    let minutes = seconds / 60 % 60;
    if days > 0 {
        format!("{days}d{hours:02}h")
    } else {
        format!("{hours:02}:{minutes:02}")
    }
}

fn source_replay_frame(frame: u64, width: usize, height: usize) -> String {
    use std::fmt::Write as _;

    const FILE_SPAN: u64 = 140;
    let file_index = (frame / FILE_SPAN) as usize % REPLAY_SOURCES.len();
    let secondary_index = (file_index + 1) % REPLAY_SOURCES.len();
    let (file_name, source) = REPLAY_SOURCES[file_index];
    let (secondary_name, secondary_source) = REPLAY_SOURCES[secondary_index];
    let lines = source.lines().collect::<Vec<_>>();
    let secondary_lines = secondary_source.lines().collect::<Vec<_>>();
    let offset = ((frame % FILE_SPAN) / 6) as usize;
    let secondary_offset = (frame as usize / 9) % secondary_lines.len().max(1);
    let body_rows = height.saturating_sub(2).max(1);
    let active_row = body_rows * 2 / 3;
    let split = width >= 100;
    let left_width = if split { width * 2 / 3 } else { width };
    let right_width = width.saturating_sub(left_width + usize::from(split));
    let spinner = ["|", "/", "-", "\\"][(frame as usize) % 4];

    let mut ansi = String::from("\x1b[H\x1b[0m");
    let heading = if split {
        format!(
            " TILCAYO SOURCE REPLAY {spinner}  {file_name}  |  {secondary_name}  FRAME {frame:06} "
        )
    } else {
        format!(" TILCAYO SOURCE REPLAY {spinner}  {file_name}  FRAME {frame:06} ")
    };
    let _ = write!(
        ansi,
        "\x1b[1;1H\x1b[7m{}\x1b[0m",
        fit_terminal_text(&heading, width)
    );

    for view_row in 0..body_rows {
        let line_index = (offset + view_row) % lines.len().max(1);
        let secondary_line_index = (secondary_offset + view_row) % secondary_lines.len().max(1);
        let active = view_row == active_row;
        let marker = if active {
            '>'
        } else if (line_index + file_index * 7) % 29 == 0 {
            '+'
        } else if (line_index + file_index * 11) % 47 == 0 {
            '-'
        } else {
            ' '
        };
        let wave = (view_row + frame as usize / 2) % 31 < 2;
        let background = match (active, marker, wave) {
            (true, _, _) => Some([37, 43, 54]),
            (_, '+', _) => Some([9, 43, 31]),
            (_, '-', _) => Some([53, 20, 31]),
            (_, _, true) => Some([8, 23, 29]),
            _ => None,
        };
        let row = view_row + 2;
        let _ = write!(ansi, "\x1b[{row};1H\x1b[0m");
        if let Some([red, green, blue]) = background {
            let _ = write!(ansi, "\x1b[48;2;{red};{green};{blue}m");
        }
        let reveal = if active {
            let available = left_width.saturating_sub(8);
            available * ((frame % 6 + 1) as usize) / 6
        } else {
            usize::MAX
        };
        source_replay_pane(
            &mut ansi,
            marker,
            line_index + 1,
            lines.get(line_index).copied().unwrap_or(""),
            left_width,
            reveal,
        );
        if split {
            ansi.push_str("\x1b[38;2;98;214;255m│\x1b[39m");
            source_replay_pane(
                &mut ansi,
                ' ',
                secondary_line_index + 1,
                secondary_lines
                    .get(secondary_line_index)
                    .copied()
                    .unwrap_or(""),
                right_width,
                usize::MAX,
            );
        }
        ansi.push_str("\x1b[0m");
    }

    let footer = format!(
        " LIVE PTY  {}x{}  embedded sources  line {:05}  RGB theme retained  ",
        width,
        height,
        offset + active_row + 1
    );
    let _ = write!(
        ansi,
        "\x1b[{height};1H\x1b[7m{}\x1b[0m",
        fit_terminal_text(&footer, width)
    );
    ansi
}

fn source_replay_pane(
    ansi: &mut String,
    marker: char,
    line_number: usize,
    source: &str,
    width: usize,
    reveal: usize,
) {
    use std::fmt::Write as _;

    if width == 0 {
        return;
    }
    let prefix = format!("{marker}{line_number:>6} ");
    let prefix = fit_terminal_text(&prefix, width.min(8));
    let _ = write!(
        ansi,
        "\x1b[38;2;{}m{prefix}\x1b[39m",
        match marker {
            '+' => "92;224;160",
            '-' => "255;116;168",
            '>' => "242;196;109",
            _ => "110;120;130",
        }
    );
    let source_width = width.saturating_sub(prefix.chars().count());
    let expanded = source.replace('\t', "    ");
    let visible = expanded
        .chars()
        .take(source_width.min(reveal))
        .collect::<String>();
    push_highlighted_source(ansi, &visible);
    let used = prefix.chars().count() + visible.chars().count();
    ansi.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
}

fn push_highlighted_source(ansi: &mut String, source: &str) {
    let characters = source.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '/' && characters.get(index + 1) == Some(&'/') {
            ansi.push_str("\x1b[38;2;92;180;130m");
            ansi.extend(characters[index..].iter());
            break;
        }
        if characters[index] == '"' {
            ansi.push_str("\x1b[38;2;242;196;109m");
            ansi.push('"');
            index += 1;
            let mut escaped = false;
            while index < characters.len() {
                let character = characters[index];
                ansi.push(character);
                index += 1;
                if character == '"' && !escaped {
                    break;
                }
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                }
            }
            ansi.push_str("\x1b[39m");
            continue;
        }
        if characters[index].is_ascii_alphabetic() || characters[index] == '_' {
            let start = index;
            while index < characters.len()
                && (characters[index].is_ascii_alphanumeric() || characters[index] == '_')
            {
                index += 1;
            }
            let word = characters[start..index].iter().collect::<String>();
            if matches!(
                word.as_str(),
                "as" | "async"
                    | "break"
                    | "const"
                    | "continue"
                    | "crate"
                    | "else"
                    | "enum"
                    | "fn"
                    | "for"
                    | "if"
                    | "impl"
                    | "let"
                    | "loop"
                    | "match"
                    | "mod"
                    | "move"
                    | "mut"
                    | "pub"
                    | "ref"
                    | "return"
                    | "self"
                    | "struct"
                    | "trait"
                    | "type"
                    | "use"
                    | "where"
                    | "while"
            ) {
                ansi.push_str("\x1b[1;38;2;255;116;168m");
                ansi.push_str(&word);
                ansi.push_str("\x1b[22;39m");
            } else if word.chars().next().is_some_and(char::is_uppercase) {
                ansi.push_str("\x1b[38;2;155;120;255m");
                ansi.push_str(&word);
                ansi.push_str("\x1b[39m");
            } else {
                ansi.push_str(&word);
            }
            continue;
        }
        if characters[index].is_ascii_digit() {
            ansi.push_str("\x1b[38;2;98;214;255m");
            while index < characters.len() && characters[index].is_ascii_hexdigit() {
                ansi.push(characters[index]);
                index += 1;
            }
            ansi.push_str("\x1b[39m");
            continue;
        }
        ansi.push(characters[index]);
        index += 1;
    }
    ansi.push_str("\x1b[39m");
}

fn fit_terminal_text(text: &str, width: usize) -> String {
    let mut fitted = text.chars().take(width).collect::<String>();
    fitted.extend(std::iter::repeat_n(
        ' ',
        width.saturating_sub(fitted.chars().count()),
    ));
    fitted
}

#[allow(clippy::too_many_arguments)]
fn render_transition(
    output: &mut [u8],
    entry_terminal: &[u8],
    demo_terminal: &[u8],
    live_terminal: &[u8],
    tunnel_map: &TunnelMap,
    width: u32,
    height: u32,
    logo: &RgbaImage,
    time: f32,
) {
    if time < RUPTURE_START_SECONDS {
        render_glitch(
            output,
            entry_terminal,
            width,
            height,
            time / RUPTURE_START_SECONDS,
        );
    } else if time < RUPTURE_START_SECONDS + RUPTURE_DURATION_SECONDS {
        render_rupture(
            output,
            entry_terminal,
            width,
            height,
            logo,
            ease((time - RUPTURE_START_SECONDS) / RUPTURE_DURATION_SECONDS),
        );
    } else if time < 7.0 {
        render_logo_hold(output, width, height, logo, (time - 5.0) / 2.0);
    } else if time < 15.0 {
        render_rotozoom(
            output,
            demo_terminal,
            width,
            height,
            logo,
            (time - 7.0) / 8.0,
        );
    } else if time < 25.0 {
        render_tunnel(
            output,
            demo_terminal,
            tunnel_map,
            width,
            height,
            (time - 15.0) / 10.0,
        );
    } else if time < 31.0 {
        // At 2/3 progress the growing core has just covered the final tunnel
        // ring. Cut to the discharge there instead of enlarging an already
        // isolated singularity for the remainder of the nominal approach.
        render_singularity_approach(
            output,
            demo_terminal,
            tunnel_map,
            width,
            height,
            (time - 25.0) / 9.0,
        );
    } else {
        render_singularity_return(output, live_terminal, width, height, (time - 31.0) / 3.0);
    }
}

fn render_glitch(output: &mut [u8], source: &[u8], width: u32, height: u32, time: f32) {
    output.fill(0);
    let frame = (time * 48.0) as i32;
    for y in 0..height as i32 {
        let band = y / 9;
        let noise = hash_i32(band + frame * 17);
        let active = noise & 7 == 0 || (time > 0.65 && noise & 3 == 0);
        let shift = if active {
            ((noise >> 5) % 31 - 15) * (1 + (time * 2.0) as i32)
        } else {
            0
        };
        for x in 0..width as i32 {
            let base = pixel_index(width, x, y);
            let red = sample(source, width, height, x + shift - 3, y, 0);
            let green = sample(source, width, height, x + shift, y, 1);
            let blue = sample(source, width, height, x + shift + 3, y, 2);
            output[base] = red;
            output[base + 1] = green;
            output[base + 2] = blue;
        }
    }
    let tear = ((time * height as f32 * 1.7) as i32).rem_euclid(height as i32);
    fill_rect(
        output,
        width,
        height,
        0,
        tear,
        width as i32,
        2,
        [224, 255, 241],
    );
}

fn render_rupture(
    output: &mut [u8],
    terminal: &[u8],
    width: u32,
    height: u32,
    logo: &RgbaImage,
    progress: f32,
) {
    let progress = progress.clamp(0.0, 1.0);
    // Several rigid impacts telegraph that something is hitting the pane from
    // behind. The aperture does not begin opening until the final, hardest hit.
    let fracture = ease(((progress - SHATTER_PROGRESS) / 0.24).clamp(0.0, 1.0));
    // Failure is abrupt, but shard travel uses the rest of the shot. Keeping
    // these clocks separate prevents debris from freezing after the aperture
    // has already reached its final size.
    let shatter = ((progress - SHATTER_PROGRESS) / (1.0 - SHATTER_PROGRESS))
        .clamp(0.0, 1.0)
        .powf(0.72);
    let (shake_x, shake_y, impact) = rupture_shake(progress, width, height);
    let logo_flight = ease(((fracture - 0.04) / 0.64).clamp(0.0, 1.0));
    let logo_scale = 0.42 + logo_flight * 0.54 + (logo_flight * std::f32::consts::PI).sin() * 0.12;

    fill_background(output, width, height, fracture);
    blit_logo(
        output,
        width,
        height,
        logo,
        logo_scale,
        0.12 + logo_flight * 0.88,
    );

    if fracture <= 0.0 {
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                // Move the terminal as one rigid pane: no rubber-sheet bulge.
                // RGB separation appears only on the hardest intact impacts.
                let source_x = (x as f32 - shake_x).round() as i32;
                let source_y = (y as f32 - shake_y).round() as i32;
                let split = (impact * 2.5).round() as i32;
                let index = pixel_index(width, x, y);
                output[index] = sample(terminal, width, height, source_x - split, source_y, 0);
                output[index + 1] = sample(terminal, width, height, source_x, source_y, 1);
                output[index + 2] = sample(terminal, width, height, source_x + split, source_y, 2);
            }
        }
    } else {
        render_screen_shards(output, terminal, width, height, shatter);
        let wide = width as f32 / height as f32 >= 1.15;
        render_fracture_edges(output, width, height, wide, fracture);
        render_rupture_debris(output, terminal, width, height, wide, shatter);
    }

    let foreground = ease(((fracture - 0.42) / 0.24).clamp(0.0, 1.0));
    blit_logo(output, width, height, logo, logo_scale, foreground);
}

fn rupture_shake(progress: f32, width: u32, height: u32) -> (f32, f32, f32) {
    let mut x = 0.0;
    let mut y = 0.0;
    let mut impact: f32 = 0.0;
    let scale = width.min(height) as f32 / 720.0;
    // Later blows arrive faster and hit harder. Each is a sharp kick followed
    // by a short, high-frequency ring-down rather than a smooth camera drift.
    for (start, duration, strength, direction) in [
        // Let the distortion settle before the first distinct blow, then
        // leave a longer pocket of silence after it. The remaining impacts
        // accelerate toward the abrupt failure at SHATTER_PROGRESS.
        (0.100, 0.100, 3.8, (0.86, -0.50)),
        (0.285, 0.090, 5.4, (-0.62, 0.78)),
        (0.390, 0.075, 7.2, (0.74, 0.67)),
        (0.475, 0.155, 12.0, (-0.82, -0.57)),
    ] {
        let age = (progress - start) / duration;
        if !(0.0..=1.0).contains(&age) {
            continue;
        }
        let envelope = (1.0 - age).powi(2);
        let kick = (age * std::f32::consts::TAU * 3.25).sin() * envelope;
        let secondary = (age * std::f32::consts::TAU * 5.0).sin() * envelope * 0.34;
        x += (direction.0 * kick - direction.1 * secondary) * strength * scale;
        y += (direction.1 * kick + direction.0 * secondary) * strength * scale;
        impact = impact.max(envelope * strength / 12.0);
    }
    (x, y, impact)
}

fn render_screen_shards(output: &mut [u8], source: &[u8], width: u32, height: u32, fracture: f32) {
    let columns = 10_i32;
    let rows = 7_i32;
    let tile_width = (width as i32 + columns - 1) / columns;
    let tile_height = (height as i32 + rows - 1) / rows;
    let center_x = width as f32 * 0.5;
    let center_y = height as f32 * 0.5;
    let diagonal = (width as f32).hypot(height as f32);

    // Tessellate the complete framebuffer into complementary triangle pairs.
    // At the instant of failure they still reconstruct the terminal; their
    // slightly different trajectories then pull cracks through the whole pane.
    for row in 0..rows {
        for column in 0..columns {
            let source_x = column * tile_width;
            let source_y = row * tile_height;
            let source_width = tile_width.min(width as i32 - source_x).max(1);
            let source_height = tile_height.min(height as i32 - source_y).max(1);
            let tile = row * columns + column;
            for half in 0_i32..2 {
                let shard = tile * 2 + half;
                let random = |salt: i32| {
                    hash_i32(shard.wrapping_mul(977).wrapping_add(salt)) as f32 / i32::MAX as f32
                };
                let delay = random(17) * 0.075;
                let phase = ((fracture - delay) / (1.0 - delay)).clamp(0.0, 1.0);
                let travel = ease(phase).powf(1.22);
                let origin_x = source_x as f32 + source_width as f32 * 0.5;
                let origin_y = source_y as f32 + source_height as f32 * 0.5;
                let mut direction_x =
                    (origin_x - center_x) / width as f32 + (random(29) * 2.0 - 1.0) * 0.24;
                let mut direction_y =
                    (origin_y - center_y) / height as f32 + (random(43) * 2.0 - 1.0) * 0.24;
                let length = (direction_x * direction_x + direction_y * direction_y)
                    .sqrt()
                    .max(0.05);
                direction_x /= length;
                direction_y /= length;
                let distance = diagonal * (0.68 + random(59) * 0.30);
                let target_x = origin_x + direction_x * distance * travel;
                let target_y = origin_y
                    + direction_y * distance * travel
                    + height as f32 * 0.14 * travel * travel;
                let scale = 1.0 + phase * (0.16 + random(71) * 0.20);
                let target_width = (source_width as f32 * scale).round() as i32;
                let target_height = (source_height as f32 * scale).round() as i32;
                let shape = if (row + column) & 1 == 0 {
                    [0_u8, 3_u8][half as usize]
                } else {
                    [1_u8, 2_u8][half as usize]
                };

                if phase > 0.10 {
                    let previous = ease((phase - 0.08).max(0.0)).powf(1.22);
                    draw_line(
                        output,
                        width,
                        height,
                        origin_x + direction_x * distance * previous,
                        origin_y + direction_y * distance * previous,
                        target_x,
                        target_y,
                        [98, 214, 255],
                        0.20 * (1.0 - phase),
                    );
                }
                let exit_fade = 1.0 - ease(((phase - 0.82) / 0.18).clamp(0.0, 1.0));
                blit_scaled_shard(
                    output,
                    source,
                    width,
                    height,
                    source_x,
                    source_y,
                    source_width,
                    source_height,
                    target_x.round() as i32 - target_width / 2,
                    target_y.round() as i32 - target_height / 2,
                    target_width.max(1),
                    target_height.max(1),
                    shape,
                    exit_fade,
                );
                outline_shard(
                    output,
                    width,
                    height,
                    target_x.round() as i32 - target_width / 2,
                    target_y.round() as i32 - target_height / 2,
                    target_width.max(1),
                    target_height.max(1),
                    shape,
                    if half == 0 {
                        [236, 255, 246]
                    } else {
                        [98, 214, 255]
                    },
                    (0.16 + phase * 0.56) * (1.0 - phase * 0.45) * exit_fade,
                );
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RuptureGeometry {
    center: f32,
    half_opening: f32,
    propagation: f32,
}

fn rupture_geometry(
    along: f32,
    cross_extent: f32,
    along_extent: f32,
    fracture: f32,
) -> RuptureGeometry {
    let axis_distance =
        ((along - along_extent * 0.5).abs() / (along_extent * 0.5).max(1.0)).clamp(0.0, 1.0);
    let reach = (fracture * 1.55).min(1.12);
    let propagation = ease(((reach - axis_distance) / 0.16).clamp(0.0, 1.0));
    let coarse = angular_noise(along / 47.0, 0x51f2);
    let fine = angular_noise(along / 13.0, 0x29a7);
    let center = cross_extent * 0.5 + coarse * cross_extent * 0.018 + fine * cross_extent * 0.006;
    let variation = 0.80 + 0.16 * angular_noise(along / 31.0, 0x173d).abs();
    let half_opening = cross_extent * 0.43 * fracture * propagation * variation;
    RuptureGeometry {
        center,
        half_opening,
        propagation,
    }
}

fn angular_noise(value: f32, seed: i32) -> f32 {
    let base = value.floor() as i32;
    let fraction = value - value.floor();
    let sample = |position: i32| hash_i32(position.wrapping_add(seed)) as f32 / i32::MAX as f32;
    (sample(base) * (1.0 - fraction) + sample(base + 1) * fraction) * 2.0 - 1.0
}

fn smooth_noise(value: f32, seed: i32) -> f32 {
    let base = value.floor() as i32;
    let fraction = value - value.floor();
    let blend = fraction * fraction * (3.0 - 2.0 * fraction);
    let sample = |position: i32| hash_i32(position.wrapping_add(seed)) as f32 / i32::MAX as f32;
    (sample(base) * (1.0 - blend) + sample(base + 1) * blend) * 2.0 - 1.0
}

fn render_fracture_edges(output: &mut [u8], width: u32, height: u32, wide: bool, fracture: f32) {
    if fracture <= 0.0 || fracture >= 0.995 {
        return;
    }
    let edge_fade = (1.0 - fracture).powf(0.7);
    let cross_extent = if wide { width } else { height } as f32;
    let along_extent = if wide { height } else { width } as f32;
    for along in 0..along_extent as i32 {
        let geometry = rupture_geometry(along as f32, cross_extent, along_extent, fracture);
        if geometry.propagation <= 0.01 {
            continue;
        }
        for side in [-1.0_f32, 1.0] {
            let edge = geometry.center + side * geometry.half_opening;
            for (offset, color, alpha) in [
                (-side * 5.0, [255, 74, 170], 0.28),
                (side * 4.0, [62, 220, 255], 0.34),
                (0.0, [236, 255, 246], 0.94),
                (side, [255, 235, 184], 0.72),
            ] {
                let cross = (edge + offset).round() as i32;
                let (x, y) = if wide { (cross, along) } else { (along, cross) };
                blend_pixel(output, width, height, x, y, color, alpha * edge_fade);
            }
        }
    }

    let branch_count = 14;
    for branch in 0..branch_count {
        let along = (branch as f32 + 0.55) / branch_count as f32 * along_extent;
        let geometry = rupture_geometry(along, cross_extent, along_extent, fracture);
        if geometry.propagation < 0.2 {
            continue;
        }
        let side = if hash_i32(branch * 71) & 1 == 0 {
            -1.0
        } else {
            1.0
        };
        let length = cross_extent
            * (0.018 + (hash_i32(branch * 131) % 100) as f32 / 4_000.0)
            * geometry.propagation;
        let drift = smooth_noise(branch as f32 * 0.73, 0x7751) * length * 0.8;
        let start_cross = geometry.center + side * geometry.half_opening;
        let end_cross = start_cross + side * length;
        let (x0, y0, x1, y1) = if wide {
            (start_cross, along, end_cross, along + drift)
        } else {
            (along, start_cross, along + drift, end_cross)
        };
        draw_line(
            output,
            width,
            height,
            x0,
            y0,
            x1,
            y1,
            [98, 214, 255],
            0.48 * edge_fade,
        );
    }
}

fn render_rupture_debris(
    output: &mut [u8],
    source: &[u8],
    width: u32,
    height: u32,
    wide: bool,
    fracture: f32,
) {
    if fracture <= 0.06 {
        return;
    }
    let cross_extent = if wide { width } else { height } as f32;
    let along_extent = if wide { height } else { width } as f32;
    // Use chunks several cells across so each fragment visibly carries a
    // recognizable piece of the terminal instead of a few anonymous pixels.
    let base_width = (width as i32 / 34).clamp(18, 54);
    let base_height = (height as i32 / 12).clamp(22, 68);
    for particle in 0_i32..52 {
        let random = |salt: i32| {
            hash_i32(particle.wrapping_mul(977).wrapping_add(salt)) as f32 / i32::MAX as f32
        };
        let origin_along = random(29) * along_extent;
        let axis = ((origin_along - along_extent * 0.5).abs() / (along_extent * 0.5).max(1.0))
            .clamp(0.0, 1.0);
        let delay = 0.04 + axis * 0.34 + random(11) * 0.20;
        let phase = ((fracture - delay) / (1.0 - delay)).clamp(0.0, 1.0);
        if phase <= 0.0 {
            continue;
        }

        let final_geometry = rupture_geometry(origin_along, cross_extent, along_extent, 1.0);
        let side = if random(47) < 0.5 { -1.0 } else { 1.0 };
        let tile_width = (base_width as f32 * (0.72 + random(59) * 1.05)).round() as i32;
        let tile_height = (base_height as f32 * (0.68 + random(71) * 0.90)).round() as i32;
        let source_cross =
            final_geometry.center + side * (3.0 + random(83) * final_geometry.half_opening * 0.72);

        let mut velocity_cross = side * (0.72 + random(101) * 0.75);
        let mut velocity_along =
            (origin_along - along_extent * 0.5) / (along_extent * 0.5).max(1.0) * 0.85
                + (random(113) * 2.0 - 1.0) * 0.38;
        let velocity_length =
            (velocity_cross * velocity_cross + velocity_along * velocity_along).sqrt();
        velocity_cross /= velocity_length.max(0.001);
        velocity_along /= velocity_length.max(0.001);
        let travel = phase.powf(1.72);
        let previous_travel = (phase - 0.10).max(0.0).powf(1.72);
        let distance = cross_extent * (0.28 + random(127) * 0.48);
        let gravity = along_extent * 0.09 * phase * phase;
        let target_cross = source_cross + velocity_cross * distance * travel;
        let target_along = origin_along + velocity_along * distance * travel + gravity;
        let previous_cross = source_cross + velocity_cross * distance * previous_travel;
        let previous_along = origin_along
            + velocity_along * distance * previous_travel
            + along_extent * 0.09 * (phase - 0.10).max(0.0).powi(2);

        let (source_x, source_y, target_x, target_y, previous_x, previous_y) = if wide {
            (
                source_cross.round() as i32,
                origin_along.round() as i32,
                target_cross.round() as i32,
                target_along.round() as i32,
                previous_cross,
                previous_along,
            )
        } else {
            (
                origin_along.round() as i32,
                source_cross.round() as i32,
                target_along.round() as i32,
                target_cross.round() as i32,
                previous_along,
                previous_cross,
            )
        };
        let center_color = [
            sample(source, width, height, source_x, source_y, 0),
            sample(source, width, height, source_x, source_y, 1),
            sample(source, width, height, source_x, source_y, 2),
        ];
        let trail_color = if center_color.iter().copied().max().unwrap_or(0) < 72 {
            [174, 220, 211]
        } else {
            center_color
        };
        draw_line(
            output,
            width,
            height,
            previous_x,
            previous_y,
            target_x as f32,
            target_y as f32,
            trail_color,
            0.42 * (1.0 - phase * 0.35) * (1.0 - ease(((phase - 0.76) / 0.24).clamp(0.0, 1.0))),
        );

        let scale = 1.0 + phase * (0.38 + random(139) * 0.52);
        let target_width = (tile_width as f32 * scale).round() as i32;
        let target_height = (tile_height as f32 * scale).round() as i32;
        let shape = particle.rem_euclid(4) as u8;
        blit_scaled_shard(
            output,
            source,
            width,
            height,
            source_x - tile_width / 2,
            source_y - tile_height / 2,
            tile_width.max(1),
            tile_height.max(1),
            target_x - target_width / 2,
            target_y - target_height / 2,
            target_width.max(1),
            target_height.max(1),
            shape,
            0.98 * (1.0 - ease(((phase - 0.76) / 0.24).clamp(0.0, 1.0))),
        );
        let outline = if particle & 1 == 0 {
            [236, 255, 246]
        } else {
            [98, 214, 255]
        };
        outline_shard(
            output,
            width,
            height,
            target_x - target_width / 2,
            target_y - target_height / 2,
            target_width.max(1),
            target_height.max(1),
            shape,
            outline,
            0.72 * (1.0 - phase * 0.25) * (1.0 - ease(((phase - 0.76) / 0.24).clamp(0.0, 1.0))),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_scaled_shard(
    output: &mut [u8],
    source: &[u8],
    width: u32,
    height: u32,
    source_x: i32,
    source_y: i32,
    source_width: i32,
    source_height: i32,
    target_x: i32,
    target_y: i32,
    target_width: i32,
    target_height: i32,
    shape: u8,
    alpha: f32,
) {
    for y in 0..target_height {
        let sample_y = source_y + y * source_height / target_height;
        for x in 0..target_width {
            let nx = x as f32 / target_width.max(1) as f32;
            let ny = y as f32 / target_height.max(1) as f32;
            let inside = match shape {
                0 => nx + ny <= 1.08,
                1 => ny <= nx + 0.08,
                2 => nx <= ny + 0.08,
                _ => nx + ny >= 0.92,
            };
            if !inside {
                continue;
            }
            let sample_x = source_x + x * source_width / target_width;
            let color = [
                sample(source, width, height, sample_x, sample_y, 0),
                sample(source, width, height, sample_x, sample_y, 1),
                sample(source, width, height, sample_x, sample_y, 2),
            ];
            blend_pixel(
                output,
                width,
                height,
                target_x + x,
                target_y + y,
                color,
                alpha,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn outline_shard(
    output: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    fragment_width: i32,
    fragment_height: i32,
    shape: u8,
    color: [u8; 3],
    alpha: f32,
) {
    let left = x as f32;
    let right = (x + fragment_width) as f32;
    let top = y as f32;
    let bottom = (y + fragment_height) as f32;
    let vertices = match shape {
        0 => [(left, top), (right, top), (left, bottom)],
        1 => [(left, top), (right, top), (right, bottom)],
        2 => [(left, top), (left, bottom), (right, bottom)],
        _ => [(right, top), (left, bottom), (right, bottom)],
    };
    for edge in 0..3 {
        let from = vertices[edge];
        let to = vertices[(edge + 1) % 3];
        draw_line(
            output, width, height, from.0, from.1, to.0, to.1, color, alpha,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    output: &mut [u8],
    width: u32,
    height: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let steps = ((x1 - x0).abs().max((y1 - y0).abs())).ceil() as i32;
    for step in 0..=steps.max(1) {
        let position = step as f32 / steps.max(1) as f32;
        let x = x0 + (x1 - x0) * position;
        let y = y0 + (y1 - y0) * position;
        blend_pixel(
            output,
            width,
            height,
            x.round() as i32,
            y.round() as i32,
            color,
            alpha,
        );
    }
}

fn render_logo_hold(output: &mut [u8], width: u32, height: u32, logo: &RgbaImage, time: f32) {
    fill_background(output, width, height, 1.0);
    let pulse = 0.96 + (time * std::f32::consts::TAU).sin() * 0.015;
    blit_logo(output, width, height, logo, pulse, 1.0);
}

fn render_rotozoom(
    output: &mut [u8],
    terminal: &[u8],
    width: u32,
    height: u32,
    logo: &RgbaImage,
    progress: f32,
) {
    fill_background(output, width, height, 1.0);
    let progress = progress.clamp(0.0, 1.0);
    let angle = progress * std::f32::consts::TAU;
    let (sin, cos) = angle.sin_cos();
    let zoom = 1.0 + 0.62 * (progress * std::f32::consts::PI).sin().powi(2);
    let terminal_alpha = ease((progress / 0.22).min(1.0));
    let center_x = width as f32 * 0.5;
    let center_y = height as f32 * 0.5;

    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let dx = (x as f32 - center_x) / zoom;
            let dy = (y as f32 - center_y) / zoom;
            let source_x = (dx * cos + dy * sin + center_x).round() as i32;
            let source_y = (-dx * sin + dy * cos + center_y).round() as i32;
            let color = sample_wrapped_rgb(terminal, width, height, source_x, source_y);
            blend_pixel(output, width, height, x, y, color, terminal_alpha);
        }
    }

    let logo_scale = 0.96 + 0.48 * (progress * std::f32::consts::PI).sin();
    let logo_alpha = (1.0 - ((progress - 0.72) / 0.28).clamp(0.0, 1.0)).powi(2);
    blit_logo(output, width, height, logo, logo_scale, logo_alpha);
}

#[derive(Clone, Copy, Default)]
struct TunnelTexel {
    angle: u16,
    depth: u16,
}

struct TunnelMap {
    width: u32,
    height: u32,
    map_width: u32,
    map_height: u32,
    pad_x: i32,
    pad_y: i32,
    x_phases: Vec<u16>,
    y_phases: Vec<u16>,
    texels: Vec<TunnelTexel>,
}

impl TunnelMap {
    const MAX_DEPTH: f32 = 14.0;

    fn new(width: u32, height: u32) -> Self {
        let pad_x = (width as f32 * 0.06).ceil() as i32 + 2;
        let pad_y = (height as f32 * 0.06).ceil() as i32 + 2;
        let map_width = width + (pad_x as u32) * 2;
        let map_height = height + (pad_y as u32) * 2;
        let half_short = width.min(height) as f32 * 0.5;
        let center_x = width as f32 * 0.5;
        let center_y = height as f32 * 0.5;
        let mut texels = Vec::with_capacity(map_width as usize * map_height as usize);
        for map_y in 0..map_height {
            let y = map_y as f32 - pad_y as f32;
            let dy = (y - center_y) / half_short;
            for map_x in 0..map_width {
                let x = map_x as f32 - pad_x as f32;
                let dx = (x - center_x) / half_short;
                let radius = dx.hypot(dy);
                let depth = 0.24 / radius.max(0.018);
                let angle = dy.atan2(dx) / std::f32::consts::TAU + 0.5;
                texels.push(TunnelTexel {
                    angle: (angle * u16::MAX as f32).round() as u16,
                    depth: (depth / Self::MAX_DEPTH * u16::MAX as f32)
                        .clamp(0.0, u16::MAX as f32)
                        .round() as u16,
                });
            }
        }
        Self {
            width,
            height,
            map_width,
            map_height,
            pad_x,
            pad_y,
            x_phases: (0..width).map(|x| phase_for_pixel(x, width)).collect(),
            y_phases: (0..height).map(|y| phase_for_pixel(y, height)).collect(),
            texels,
        }
    }

    #[inline]
    fn sample_screen(&self, x: i32, y: i32, center_x: f32, center_y: f32) -> TunnelTexel {
        let map_x = (x as f32 - (center_x - self.width as f32 * 0.5)).round() as i32 + self.pad_x;
        let map_y = (y as f32 - (center_y - self.height as f32 * 0.5)).round() as i32 + self.pad_y;
        self.sample_map(map_x, map_y)
    }

    #[inline]
    fn sample_canonical(&self, x: f32, y: f32) -> TunnelTexel {
        self.sample_map(x.round() as i32 + self.pad_x, y.round() as i32 + self.pad_y)
    }

    #[inline]
    fn sample_map(&self, x: i32, y: i32) -> TunnelTexel {
        let x = x.clamp(0, self.map_width as i32 - 1) as usize;
        let y = y.clamp(0, self.map_height as i32 - 1) as usize;
        self.texels[y * self.map_width as usize + x]
    }

    #[inline]
    fn decode_depth(texel: TunnelTexel) -> f32 {
        texel.depth as f32 / u16::MAX as f32 * Self::MAX_DEPTH
    }

    #[inline]
    fn wall_light(depth: f32) -> f32 {
        let radius = 0.24 / depth.max(0.000_1);
        (0.38 + radius.min(1.0) * 0.62) * (radius / 0.11).clamp(0.0, 1.0)
    }
}

fn render_tunnel(
    output: &mut [u8],
    terminal: &[u8],
    tunnel_map: &TunnelMap,
    width: u32,
    height: u32,
    progress: f32,
) {
    debug_assert_eq!((tunnel_map.width, tunnel_map.height), (width, height));
    let progress = progress.clamp(0.0, 1.0);
    let curl = ease((progress / 0.30).min(1.0));
    let fully_curled = curl >= 0.999;
    // Keep a baseline forward velocity while the plane finishes curling, then
    // let the nonlinear term take over. Easing and exponentiating the same
    // clock here previously created a conspicuous near-stop before acceleration.
    let drive = ((progress - 0.12) / 0.88).clamp(0.0, 1.0);
    let acceleration = drive * 0.46 + drive.powf(2.6) * 0.54;
    let travel = acceleration * 9.5;
    let stretch = drive.powf(1.7) * 5.5;
    let center_x = width as f32 * (0.5 + 0.045 * (travel * 2.05).sin());
    let center_y = height as f32 * (0.5 + 0.045 * (travel * 1.47).sin());

    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let texel = tunnel_map.sample_screen(x, y, center_x, center_y);
            let depth = TunnelMap::decode_depth(texel);
            let stretched_depth = depth / (1.0 + stretch);
            let tunnel_u = texel
                .angle
                .wrapping_add(phase_from_cycles(stretched_depth * 0.055 + travel * 0.035));
            let tunnel_v = phase_from_cycles(stretched_depth + travel);

            // Deform the final, flat rotozoom frame into the tunnel by moving
            // its texture coordinates along the shortest wrapped 16-bit phase.
            // Once curled, phase overflow supplies texture wrapping for free.
            let (source_u, source_v) = if fully_curled {
                (tunnel_u, tunnel_v)
            } else {
                (
                    phase_lerp(tunnel_map.x_phases[x as usize], tunnel_u, curl),
                    phase_lerp(tunnel_map.y_phases[y as usize], tunnel_v, curl),
                )
            };
            let mut color = sample_phase_rgb(terminal, width, height, source_u, source_v);
            let lighting = 1.0 + (TunnelMap::wall_light(depth) - 1.0) * curl;
            for channel in &mut color {
                *channel = (*channel as f32 * lighting) as u8;
            }
            let index = pixel_index(width, x, y);
            output[index..index + 3].copy_from_slice(&color);
        }
    }
}

fn phase_for_pixel(pixel: u32, extent: u32) -> u16 {
    (((u64::from(pixel) << 16) + u64::from(extent - 1)) / u64::from(extent)) as u16
}

fn phase_from_cycles(cycles: f32) -> u16 {
    (cycles.mul_add(65_536.0, 0.5).floor() as i64) as u16
}

fn phase_lerp(from: u16, to: u16, amount: f32) -> u16 {
    let delta = to.wrapping_sub(from) as i16;
    from.wrapping_add((delta as f32 * amount).round() as i16 as u16)
}

fn sample_phase_rgb(pixels: &[u8], width: u32, height: u32, u: u16, v: u16) -> [u8; 3] {
    let x = (u32::from(u) * width) >> 16;
    let y = (u32::from(v) * height) >> 16;
    let index = (y as usize * width as usize + x as usize) * 3;
    [pixels[index], pixels[index + 1], pixels[index + 2]]
}

fn render_singularity_approach(
    output: &mut [u8],
    terminal: &[u8],
    tunnel_map: &TunnelMap,
    width: u32,
    height: u32,
    progress: f32,
) {
    debug_assert_eq!((tunnel_map.width, tunnel_map.height), (width, height));
    output.fill(0);
    let progress = progress.clamp(0.0, 1.0);
    let half_short = width.min(height) as f32 * 0.5;
    let final_travel = 9.5_f32;
    let start_x = width as f32 * (0.5 + 0.045 * (final_travel * 2.05).sin());
    let start_y = height as f32 * (0.5 + 0.045 * (final_travel * 1.47).sin());
    let settle = ease((progress / 0.45).min(1.0));
    let center_x = start_x + (width as f32 * 0.5 - start_x) * settle;
    let center_y = start_y + (height as f32 * 0.5 - start_y) * settle;

    render_starfield(output, width, height, progress, center_x, center_y);

    // The cylindrical tunnel remains intact while its complete projection
    // contracts into the central light. Restricting work to its shrinking
    // bounding box also avoids the old full-screen accretion-disk cost.
    let shrink = ease(progress).powf(0.58);
    let scale = (1.0 - shrink).max(0.008);
    let initial_outer =
        ((width as f32 / half_short).powi(2) + (height as f32 / half_short).powi(2)).sqrt() * 0.55;
    let outer = initial_outer * (1.0 - settle) + settle;
    let radius_px = half_short * scale * outer;
    let x0 = (center_x - radius_px - 2.0).floor().max(0.0) as i32;
    let x1 = (center_x + radius_px + 2.0).ceil().min(width as f32) as i32;
    let y0 = (center_y - radius_px - 2.0).floor().max(0.0) as i32;
    let y1 = (center_y + radius_px + 2.0).ceil().min(height as f32) as i32;
    let travel = final_travel + progress * 18.0 + progress * progress * 12.0;
    let stretch = 6.5 + progress * 12.0;

    for y in y0..y1 {
        for x in x0..x1 {
            let canonical_x = width as f32 * 0.5 + (x as f32 - center_x) / scale;
            let canonical_y = height as f32 * 0.5 + (y as f32 - center_y) / scale;
            let texel = tunnel_map.sample_canonical(canonical_x, canonical_y);
            let depth = TunnelMap::decode_depth(texel);
            let radius = 0.24 / depth.max(0.000_1);
            if progress > 0.001 && radius >= outer {
                continue;
            }
            let coverage = if progress <= 0.001 {
                1.0
            } else {
                ease(((outer - radius) / 0.075).clamp(0.0, 1.0))
            };
            let source_u = texel
                .angle
                .wrapping_add(phase_from_cycles(depth * 0.055 / stretch + travel * 0.035));
            let source_v = phase_from_cycles(depth / stretch + travel);
            let source = sample_phase_rgb(terminal, width, height, source_u, source_v);
            let lighting = TunnelMap::wall_light(depth) * coverage;
            let ring_coordinate = radius * 7.0 - travel * 0.09;
            let ring = 1.0
                - (ring_coordinate - ring_coordinate.round())
                    .abs()
                    .mul_add(1.7, 0.0)
                    .min(0.22);
            let index = pixel_index(width, x, y);
            for channel in 0..3 {
                output[index + channel] = (source[channel] as f32 * lighting * ring) as u8;
            }
        }
    }

    let glow = ease((progress / 0.72).min(1.0));
    if glow > 0.0 {
        // The destination grows as the tunnel contracts, visibly swallowing
        // the innermost wall instead of waiting for the tunnel to disappear.
        let singularity = glow * (0.35 + progress * 14.0);
        draw_singularity_glow(output, width, height, center_x, center_y, singularity);
    }
}

fn render_starfield(
    output: &mut [u8],
    width: u32,
    height: u32,
    progress: f32,
    center_x: f32,
    center_y: f32,
) {
    let alpha = ease((progress / 0.14).min(1.0));
    if alpha <= 0.0 {
        return;
    }

    // Keep enough points visible around the opaque tunnel even at modest
    // framebuffer sizes. Brightness is independent of the scene fade: the
    // old code multiplied by alpha here and again in blend_pixel, which made
    // almost every star disappear during the reveal.
    let count = (width as usize * height as usize / 2_200).clamp(220, 1_600);
    let expansion = 1.0 + progress * progress * 0.22;
    for star in 0..count as i32 {
        let random = |salt: i32| {
            hash_i32(star.wrapping_mul(1_009).wrapping_add(salt)) as f32 / i32::MAX as f32
        };
        let base_x = random(17) * width as f32;
        let base_y = random(31) * height as f32;
        let x = center_x + (base_x - center_x) * expansion;
        let y = center_y + (base_y - center_y) * expansion;
        let phase = random(43) * std::f32::consts::TAU;
        let twinkle = 0.68 + 0.32 * (phase + progress * 18.0).sin();
        let brightness = (165.0 + 90.0 * twinkle) as u8;
        let tint = random(59);
        let color = if tint < 0.16 {
            [
                brightness.saturating_sub(18),
                brightness.saturating_sub(8),
                brightness,
            ]
        } else if tint > 0.86 {
            [
                brightness,
                brightness.saturating_sub(8),
                brightness.saturating_sub(22),
            ]
        } else {
            [brightness, brightness, brightness]
        };
        let x = x.round() as i32;
        let y = y.round() as i32;
        blend_pixel(output, width, height, x, y, color, alpha);

        let size = random(47);
        let core_alpha = alpha * (0.34 + size * 0.20);
        blend_pixel(output, width, height, x + 1, y, color, core_alpha);
        blend_pixel(output, width, height, x, y + 1, color, core_alpha);
        if size > 0.56 {
            let arm_alpha = alpha * if size > 0.92 { 0.76 } else { 0.46 };
            blend_pixel(output, width, height, x - 1, y, color, arm_alpha);
            blend_pixel(output, width, height, x + 1, y, color, arm_alpha);
            blend_pixel(output, width, height, x, y - 1, color, arm_alpha);
            blend_pixel(output, width, height, x, y + 1, color, arm_alpha);
        }
        if size > 0.96 {
            let halo = alpha * 0.22;
            blend_pixel(output, width, height, x - 2, y, color, halo);
            blend_pixel(output, width, height, x + 2, y, color, halo);
            blend_pixel(output, width, height, x, y - 2, color, halo);
            blend_pixel(output, width, height, x, y + 2, color, halo);
        }
    }
}

#[allow(dead_code)]
fn render_black_hole(output: &mut [u8], terminal: &[u8], width: u32, height: u32, progress: f32) {
    output.fill(0);
    let progress = progress.clamp(0.0, 1.0);
    let suction = ease((progress / 0.72).min(1.0));
    let disk_form = ease((progress / 0.60).min(1.0));
    let consume = ease(((progress - 0.72) / 0.28).clamp(0.0, 1.0));
    let material = 1.0 - consume;
    let appear = ease((progress / 0.32).min(1.0));
    let horizon = (0.018 + appear * 0.17) * material + 0.004 * consume;
    let disk_outer = horizon + material * 1.34;
    let disk_inner = horizon * 1.08;
    let half_short = width.min(height) as f32 * 0.5;
    let final_travel = 9.5_f32;
    let tunnel_center_x = width as f32 * (0.5 + 0.045 * (final_travel * 2.05).sin());
    let tunnel_center_y = height as f32 * (0.5 + 0.045 * (final_travel * 1.47).sin());
    let center_x = tunnel_center_x + (width as f32 * 0.5 - tunnel_center_x) * suction;
    let center_y = tunnel_center_y + (height as f32 * 0.5 - tunnel_center_y) * suction;
    // Preserve velocity through the cut while the tunnel material winds into
    // the disk. The terminal texture remains the source for both surfaces.
    let texture_travel = final_travel + progress * 26.0 + progress.powf(2.4) * 18.0;
    let texture_stretch = 6.5 + suction * 17.0;
    let inclination = 0.22;
    let tube_motion = ease((progress / 0.62).min(1.0));
    let mouth_x = center_x - disk_outer * half_short;
    let mouth_y = center_y;
    let bezier = |start: f32, control_1: f32, control_2: f32, end: f32| {
        let inverse = 1.0 - tube_motion;
        inverse.powi(3) * start
            + 3.0 * inverse.powi(2) * tube_motion * control_1
            + 3.0 * inverse * tube_motion.powi(2) * control_2
            + tube_motion.powi(3) * end
    };
    // The final control point sits below the leftmost disk point, so the
    // tunnel's centerline arrives vertically: tangent to the rotating disk.
    let tube_center_x = bezier(
        tunnel_center_x,
        tunnel_center_x - half_short * 0.28,
        mouth_x,
        mouth_x,
    );
    let tube_center_y = bezier(
        tunnel_center_y,
        tunnel_center_y + half_short * 0.10,
        mouth_y + half_short * 0.46,
        mouth_y,
    );
    let tube_scale = ((1.0 - tube_motion).powf(0.72) * material).max(0.003);
    let initial_outer =
        ((width as f32 / half_short).powi(2) + (height as f32 / half_short).powi(2)).sqrt() * 0.55;
    let tube_outer = initial_outer * (1.0 - tube_motion) + 1.0 * tube_motion;

    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let dx = (x as f32 - center_x) / half_short;
            let dy = (y as f32 - center_y) / half_short;
            let radius = dx.hypot(dy);
            let angle = dy.atan2(dx) / std::f32::consts::TAU + 0.5;

            // Keep the tunnel cylindrical. Its projected mouth recedes, moves
            // to the disk's left side, and bends progressively more at depth;
            // only that distant end deforms instead of the whole framebuffer.
            let tube_dx = (x as f32 - tube_center_x) / (half_short * tube_scale);
            let tube_dy = (y as f32 - tube_center_y) / (half_short * tube_scale);
            let projected_radius = tube_dx.hypot(tube_dy);
            let depth_weight = (1.0 - projected_radius / tube_outer.max(0.001))
                .clamp(0.0, 1.0)
                .powi(2);
            let bent_dx = tube_dx + tube_motion * depth_weight * 0.46;
            let bent_dy = tube_dy + tube_motion * depth_weight * 0.24;
            let tunnel_radius = bent_dx.hypot(bent_dy);
            let tunnel_angle = bent_dy.atan2(bent_dx) / std::f32::consts::TAU + 0.5;
            let tube_coverage = if tube_motion <= 0.001 {
                1.0
            } else {
                ease(((tube_outer - projected_radius) / 0.085).clamp(0.0, 1.0))
            };
            let depth = 0.24 / tunnel_radius.max(0.018);
            let swirl = suction * 0.018 / (tunnel_radius + 0.045);
            let tunnel_x =
                ((tunnel_angle + swirl + depth * 0.055 / texture_stretch + texture_travel * 0.035)
                    * width as f32)
                    .round() as i32;
            let tunnel_y =
                ((depth / texture_stretch + texture_travel) * height as f32).round() as i32;
            let tunnel = sample_wrapped_rgb(terminal, width, height, tunnel_x, tunnel_y);
            let tunnel_light =
                (0.34 + tunnel_radius.min(1.0) * 0.66) * (tunnel_radius / 0.10).clamp(0.0, 1.0);
            let mut color = [0_u8; 3];
            for channel in 0..3 {
                color[channel] = (tunnel[channel] as f32 * tunnel_light * tube_coverage) as u8;
            }
            let mouth_edge = (-(projected_radius - tube_outer).abs() * 46.0).exp()
                * tube_motion.powi(3)
                * material;
            color = mix_rgb(color, [244, 246, 248], mouth_edge * 0.52);
            let ring_coordinate = tunnel_radius * 6.0 - texture_travel * 0.11;
            let ring_distance = (ring_coordinate - ring_coordinate.round()).abs();
            let depth_rings =
                (-ring_distance * 34.0).exp() * tube_coverage * tube_motion * material * 0.28;
            color = mix_rgb(color, [234, 238, 242], depth_rings);

            // Project the terminal onto a thin, nearly edge-on rotating disk.
            let plane_y = dy / inclination;
            let disk_radius = dx.hypot(plane_y);
            let disk_angle = plane_y.atan2(dx) / std::f32::consts::TAU + 0.5;
            let inner_edge = ease(((disk_radius - disk_inner) / 0.055).clamp(0.0, 1.0));
            let outer_edge = ease(((disk_outer - disk_radius) / 0.24).clamp(0.0, 1.0));
            let disk_alpha = inner_edge * outer_edge * disk_form * material;
            let heat = (-(disk_radius - disk_inner).max(0.0) * 2.8).exp();
            let doppler = 0.72 + 0.28 * (disk_angle * std::f32::consts::TAU).cos();
            let fine_bands =
                (disk_radius * 92.0 - texture_travel * 1.7 + disk_angle * 9.0).sin() * 0.035;
            let brightness = (0.78 + heat * 0.34 + fine_bands) * doppler;
            let disk_color = [
                (255.0 * brightness).min(255.0) as u8,
                (252.0 * brightness).min(255.0) as u8,
                (240.0 * brightness).min(255.0) as u8,
            ];

            // The far side is drawn first, then the black event horizon, then
            // the near side. This lets the foreground disk cross the silhouette.
            if plane_y < 0.0 {
                color = mix_rgb(color, disk_color, disk_alpha);
            }
            if radius < horizon {
                color = mix_rgb(color, [0, 0, 0], disk_form);
            }
            if plane_y >= 0.0 {
                color = mix_rgb(color, disk_color, disk_alpha);
            }

            // The far side is gravitationally lensed into the broad white
            // arches above and below the silhouette. A soft bloom surrounds a
            // much narrower photon ring, matching the high-key reference.
            let vertical = (angle * std::f32::consts::TAU).sin().abs();
            let lens_radius = horizon + 0.19 * material;
            let arc_distance = (radius - lens_radius).abs();
            let hemisphere = if dy < 0.0 { 1.0 } else { 0.78 };
            let lens = (-arc_distance * 24.0).exp()
                * (0.10 + vertical.powf(0.65) * 0.90)
                * disk_form
                * material
                * hemisphere;
            let bloom = (-arc_distance * 8.0).exp() * vertical.sqrt() * disk_form * material * 0.34;
            color = mix_rgb(color, [230, 232, 235], bloom);
            color = mix_rgb(color, [255, 253, 246], lens.min(0.98));
            let photon_bloom =
                (-(radius - horizon).abs() * 34.0).exp() * disk_form * material * 0.34;
            color = mix_rgb(color, [238, 240, 244], photon_bloom);
            let photon = (-(radius - horizon).abs() * 135.0).exp() * disk_form * material;
            color = mix_rgb(color, [255, 255, 252], photon.min(0.99));

            let index = pixel_index(width, x, y);
            output[index..index + 3].copy_from_slice(&color);
        }
    }

    if consume > 0.0 {
        draw_singularity_glow(output, width, height, center_x, center_y, consume.powf(3.0));
    }
}

fn mix_rgb(base: [u8; 3], layer: [u8; 3], alpha: f32) -> [u8; 3] {
    let alpha = alpha.clamp(0.0, 1.0);
    std::array::from_fn(|channel| {
        (base[channel] as f32 * (1.0 - alpha) + layer[channel] as f32 * alpha) as u8
    })
}

fn render_singularity_return(
    output: &mut [u8],
    terminal: &[u8],
    _width: u32,
    _height: u32,
    progress: f32,
) {
    let progress = progress.clamp(0.0, 1.0);
    output.copy_from_slice(terminal);
    // Discharge on the first frame after the final tunnel ring is consumed;
    // there is no separate singularity hold or charging beat.
    let flash = (1.0 - progress / 0.45).clamp(0.0, 1.0).powi(2);
    let flash_color = [255.0, 241.0, 205.0];
    for pixel in output.chunks_exact_mut(3) {
        for channel in 0..3 {
            pixel[channel] =
                (pixel[channel] as f32 * (1.0 - flash) + flash_color[channel] * flash) as u8;
        }
    }
}

fn draw_singularity_glow(
    output: &mut [u8],
    width: u32,
    height: u32,
    center_x: f32,
    center_y: f32,
    intensity: f32,
) {
    let radius = (width.min(height) as f32 * 0.035 * intensity.sqrt()).max(3.0);
    let extent = radius.ceil() as i32;
    for y in -extent..=extent {
        for x in -extent..=extent {
            let distance = (x as f32).hypot(y as f32) / radius;
            if distance > 1.0 {
                continue;
            }
            let core = (1.0 - distance).powi(3) * intensity;
            blend_pixel(
                output,
                width,
                height,
                (center_x + x as f32).round() as i32,
                (center_y + y as f32).round() as i32,
                [255, 235, 184],
                core.min(1.0),
            );
        }
    }
}

struct TerminalRenderer {
    regular: Font,
    bold: Option<Font>,
    italic: Option<Font>,
    bold_italic: Option<Font>,
    fallback: Font,
    font_database: fontdb::Database,
    system_fallbacks: Vec<Font>,
    missing_glyphs: HashSet<char>,
    default_foreground: [u8; 3],
    default_background: [u8; 3],
    cache: HashMap<GlyphKey, CachedGlyph>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct GlyphKey {
    face: u16,
    character: char,
    pixel_size: u16,
}

struct CachedGlyph {
    metrics: Metrics,
    bitmap: Vec<u8>,
    ascent: f32,
    descent: f32,
}

impl TerminalRenderer {
    fn new(
        info: &TerminalFontInfo,
        default_foreground: [u8; 3],
        default_background: [u8; 3],
    ) -> Result<Self, Box<dyn Error>> {
        let fallback =
            Font::from_bytes(FALLBACK_FONT, FontSettings::default()).map_err(io::Error::other)?;
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        let regular = info
            .family()
            .and_then(|name| load_font_by_postscript_name(&database, name))
            .unwrap_or_else(|| {
                Font::from_bytes(FALLBACK_FONT, FontSettings::default())
                    .expect("bundled JetBrains Mono is valid")
            });
        Ok(Self {
            regular,
            bold: info
                .bold()
                .and_then(|name| load_font_by_postscript_name(&database, name)),
            italic: info
                .italic()
                .and_then(|name| load_font_by_postscript_name(&database, name)),
            bold_italic: info
                .bold_italic()
                .and_then(|name| load_font_by_postscript_name(&database, name)),
            fallback,
            font_database: database,
            system_fallbacks: Vec::new(),
            missing_glyphs: HashSet::new(),
            default_foreground,
            default_background,
            cache: HashMap::new(),
        })
    }

    fn clear_cache(&mut self) {
        self.cache.clear();
    }

    fn render(&mut self, output: &mut [u8], width: u32, height: u32, screen: &Screen) {
        for pixel in output.chunks_exact_mut(3) {
            pixel.copy_from_slice(&self.default_background);
        }
        self.render_cells(output, width, height, screen);
    }

    fn render_cells(&mut self, output: &mut [u8], width: u32, height: u32, screen: &Screen) {
        let (rows, cols) = screen.size();
        for row in 0..rows {
            let y0 = (u32::from(row) * height / u32::from(rows)) as i32;
            let y1 = (u32::from(row + 1) * height / u32::from(rows)) as i32;
            for col in 0..cols {
                let x0 = (u32::from(col) * width / u32::from(cols)) as i32;
                let x1 = (u32::from(col + 1) * width / u32::from(cols)) as i32;
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                let mut foreground = terminal_color(
                    cell.fgcolor(),
                    true,
                    self.default_foreground,
                    self.default_background,
                );
                let mut background = terminal_color(
                    cell.bgcolor(),
                    false,
                    self.default_foreground,
                    self.default_background,
                );
                if cell.inverse() {
                    std::mem::swap(&mut foreground, &mut background);
                }
                fill_rect(output, width, height, x0, y0, x1 - x0, y1 - y0, background);
                if !cell.is_wide_continuation() {
                    let glyph_x1 = if cell.is_wide() {
                        ((u32::from(col) + 2).min(u32::from(cols)) * width / u32::from(cols)) as i32
                    } else {
                        x1
                    };
                    for character in cell.contents().chars() {
                        self.draw_glyph(
                            output,
                            width,
                            height,
                            x0,
                            y0,
                            glyph_x1,
                            y1,
                            character,
                            foreground,
                            cell.bold(),
                            cell.italic(),
                        );
                    }
                }
                if cell.underline() {
                    fill_rect(
                        output,
                        width,
                        height,
                        x0,
                        y1 - ((y1 - y0) / 10).max(1),
                        x1 - x0,
                        ((y1 - y0) / 10).max(1),
                        foreground,
                    );
                }
            }
        }
        if !screen.hide_cursor() {
            let (row, col) = screen.cursor_position();
            let x0 = (u32::from(col) * width / u32::from(cols)) as i32;
            let x1 = (u32::from(col + 1) * width / u32::from(cols)) as i32;
            let y1 = (u32::from(row + 1) * height / u32::from(rows)) as i32;
            fill_rect(
                output,
                width,
                height,
                x0,
                y1 - 2,
                (x1 - x0).max(1),
                2,
                self.default_foreground,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glyph(
        &mut self,
        output: &mut [u8],
        width: u32,
        height: u32,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        character: char,
        color: [u8; 3],
        bold: bool,
        italic: bool,
    ) {
        let cell_width = (x1 - x0).max(1);
        let cell_height = (y1 - y0).max(1);
        let mut face = match (bold, italic) {
            (true, true) if self.bold_italic.is_some() => 3,
            (true, false) if self.bold.is_some() => 1,
            (false, true) if self.italic.is_some() => 2,
            _ => 0,
        };
        if !self.font_for_face(face).has_glyph(character) {
            face = if self.fallback.has_glyph(character) {
                4
            } else if let Some(index) = self
                .system_fallbacks
                .iter()
                .position(|font| font.has_glyph(character))
            {
                5 + index as u16
            } else if self.missing_glyphs.contains(&character) {
                return;
            } else if let Some(font) =
                load_system_font_for_character(&self.font_database, character)
            {
                self.system_fallbacks.push(font);
                4 + self.system_fallbacks.len() as u16
            } else {
                // Do not rasterize a .notdef box from JetBrains Mono and call
                // it the requested character when no installed font has it.
                self.missing_glyphs.insert(character);
                return;
            };
        }
        let line_at_one = self.font_for_face(face).horizontal_line_metrics(1.0);
        let em_size = line_at_one
            .map(|metrics| cell_height as f32 * 0.92 / metrics.new_line_size)
            .unwrap_or(cell_height as f32 * 0.82)
            .clamp(1.0, 256.0);
        let pixel_size = (em_size * 64.0).round() as u16;
        let key = GlyphKey {
            face,
            character,
            pixel_size,
        };
        if !self.cache.contains_key(&key) {
            let cached = {
                let font = self.font_for_face(face);
                let (metrics, bitmap) = font.rasterize(character, em_size);
                let line = font.horizontal_line_metrics(em_size);
                CachedGlyph {
                    metrics,
                    bitmap,
                    ascent: line.map_or(em_size * 0.8, |line| line.ascent),
                    descent: line.map_or(-em_size * 0.2, |line| line.descent),
                }
            };
            self.cache.insert(key, cached);
        }
        let glyph = &self.cache[&key];
        let line_height = glyph.ascent - glyph.descent;
        let baseline = y0 as f32 + (cell_height as f32 - line_height) * 0.5 + glyph.ascent;
        let origin_x = x0 as f32 + (cell_width as f32 - glyph.metrics.advance_width) * 0.5;
        let draw_x = origin_x.round() as i32 + glyph.metrics.xmin;
        let draw_y =
            (baseline - glyph.metrics.ymin as f32 - glyph.metrics.height as f32).round() as i32;
        for gy in 0..glyph.metrics.height {
            for gx in 0..glyph.metrics.width {
                let alpha = glyph.bitmap[gy * glyph.metrics.width + gx] as f32 / 255.0;
                if alpha > 0.0 {
                    blend_pixel(
                        output,
                        width,
                        height,
                        draw_x + gx as i32,
                        draw_y + gy as i32,
                        color,
                        alpha,
                    );
                }
            }
        }
    }

    fn font_for_face(&self, face: u16) -> &Font {
        match face {
            1 => self.bold.as_ref().unwrap_or(&self.regular),
            2 => self.italic.as_ref().unwrap_or(&self.regular),
            3 => self.bold_italic.as_ref().unwrap_or(&self.regular),
            4 => &self.fallback,
            5.. => &self.system_fallbacks[usize::from(face - 5)],
            _ => &self.regular,
        }
    }
}

fn load_font_by_postscript_name(database: &fontdb::Database, name: &str) -> Option<Font> {
    let face = database
        .faces()
        .find(|face| face.post_script_name.eq_ignore_ascii_case(name))?;
    database
        .with_face_data(face.id, |data, collection_index| {
            Font::from_bytes(
                data,
                FontSettings {
                    collection_index,
                    ..FontSettings::default()
                },
            )
            .ok()
        })
        .flatten()
}

fn load_system_font_for_character(database: &fontdb::Database, character: char) -> Option<Font> {
    database.faces().find_map(|face| {
        database
            .with_face_data(face.id, |data, collection_index| {
                Font::from_bytes(
                    data,
                    FontSettings {
                        collection_index,
                        ..FontSettings::default()
                    },
                )
                .ok()
                .filter(|font| font.has_glyph(character))
            })
            .flatten()
    })
}

fn fill_background(output: &mut [u8], width: u32, height: u32, intensity: f32) {
    for y in 0..height as i32 {
        let gradient = y as f32 / height as f32;
        let color = [
            (5.0 + 8.0 * gradient * intensity) as u8,
            (4.0 + 5.0 * gradient * intensity) as u8,
            (3.0 + 3.0 * gradient * intensity) as u8,
        ];
        fill_rect(output, width, height, 0, y, width as i32, 1, color);
    }
}

fn blit_logo(
    output: &mut [u8],
    width: u32,
    height: u32,
    logo: &RgbaImage,
    scale: f32,
    opacity: f32,
) {
    if opacity <= 0.0 {
        return;
    }
    let maximum_width = width as f32 * 0.92 * scale;
    let maximum_height = height as f32 * 0.72 * scale;
    let fit = (maximum_width / logo.width() as f32).min(maximum_height / logo.height() as f32);
    let target_w = (logo.width() as f32 * fit).max(1.0) as i32;
    let target_h = (logo.height() as f32 * fit).max(1.0) as i32;
    let x0 = (width as i32 - target_w) / 2;
    let y0 = (height as i32 - target_h) / 2;
    for dy in 0..target_h {
        let sy = (dy as u32 * logo.height() / target_h as u32).min(logo.height() - 1);
        for dx in 0..target_w {
            let sx = (dx as u32 * logo.width() / target_w as u32).min(logo.width() - 1);
            let pixel = logo.get_pixel(sx, sy).0;
            let alpha = pixel[3] as f32 / 255.0 * opacity;
            if alpha > 0.0 {
                blend_pixel(
                    output,
                    width,
                    height,
                    x0 + dx,
                    y0 + dy,
                    [pixel[0], pixel[1], pixel[2]],
                    alpha,
                );
            }
        }
    }
}

fn sample(pixels: &[u8], width: u32, height: u32, x: i32, y: i32, channel: usize) -> u8 {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        0
    } else {
        pixels[pixel_index(width, x, y) + channel]
    }
}

fn sample_wrapped_rgb(pixels: &[u8], width: u32, height: u32, x: i32, y: i32) -> [u8; 3] {
    let x = x.rem_euclid(width as i32);
    let y = y.rem_euclid(height as i32);
    let index = pixel_index(width, x, y);
    [pixels[index], pixels[index + 1], pixels[index + 2]]
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    rect_width: i32,
    rect_height: i32,
    color: [u8; 3],
) {
    for py in y.max(0)..(y + rect_height).min(height as i32) {
        for px in x.max(0)..(x + rect_width).min(width as i32) {
            set_pixel(pixels, width, height, px, py, color);
        }
    }
}

fn blend_pixel(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    color: [u8; 3],
    alpha: f32,
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let index = pixel_index(width, x, y);
    for channel in 0..3 {
        pixels[index + channel] =
            (pixels[index + channel] as f32 * (1.0 - alpha) + color[channel] as f32 * alpha) as u8;
    }
}

fn set_pixel(pixels: &mut [u8], width: u32, height: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let index = pixel_index(width, x, y);
    pixels[index..index + 3].copy_from_slice(&color);
}

fn pixel_index(width: u32, x: i32, y: i32) -> usize {
    (y as usize * width as usize + x as usize) * 3
}

fn hash_i32(mut value: i32) -> i32 {
    value = value.wrapping_mul(0x45d9f3b);
    value ^= value >> 16;
    value = value.wrapping_mul(0x45d9f3b);
    value ^= value >> 16;
    value & i32::MAX
}

fn ease(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

fn terminal_color(
    color: Color,
    foreground: bool,
    default_foreground: [u8; 3],
    default_background: [u8; 3],
) -> [u8; 3] {
    match color {
        Color::Default if foreground => default_foreground,
        Color::Default => default_background,
        Color::Rgb(red, green, blue) => [red, green, blue],
        Color::Idx(index) => indexed_color(index),
    }
}

fn indexed_color(index: u8) -> [u8; 3] {
    const ANSI: [[u8; 3]; 16] = [
        [0, 0, 0],
        [205, 49, 49],
        [13, 188, 121],
        [229, 229, 16],
        [36, 114, 200],
        [188, 63, 188],
        [17, 168, 205],
        [229, 229, 229],
        [102, 102, 102],
        [241, 76, 76],
        [35, 209, 139],
        [245, 245, 67],
        [59, 142, 234],
        [214, 112, 214],
        [41, 184, 219],
        [255, 255, 255],
    ];
    if index < 16 {
        return ANSI[index as usize];
    }
    if index >= 232 {
        let value = 8 + (index - 232) * 10;
        return [value, value, value];
    }
    let cube = index - 16;
    let component = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
    [
        component(cube / 36),
        component((cube / 6) % 6),
        component(cube % 6),
    ]
}

fn configured_shell_command(
    shell: &str,
    shell_name: &str,
) -> io::Result<(CommandBuilder, Option<tempfile::TempDir>)> {
    let mut command = CommandBuilder::new(shell);
    let mut shell_config = None;

    if shell_name.contains("bash") {
        let config = tempfile::tempdir()?;
        let rcfile = config.path().join("bashrc");
        std::fs::write(
            &rcfile,
            concat!(
                "if [ -r \"$HOME/.bashrc\" ]; then . \"$HOME/.bashrc\"; fi\n",
                "PS1='\\[\\e[38;2;242;196;109m\\]tilcayo\\[\\e[0m\\] ",
                "\\[\\e[38;2;98;214;255m\\]$\\[\\e[0m\\] '\n",
            ),
        )?;
        command.arg("--rcfile");
        command.arg(&rcfile);
        command.arg("-i");
        shell_config = Some(config);
    } else if shell_name.contains("zsh") {
        let config = tempfile::tempdir()?;
        let original_zdotdir = env::var_os("ZDOTDIR")
            .or_else(|| env::var_os("HOME"))
            .unwrap_or_else(|| ".".into());
        std::fs::write(
            config.path().join(".zshenv"),
            concat!(
                "export ZDOTDIR=\"$TILCAYO_ORIGINAL_ZDOTDIR\"\n",
                "if [[ -r \"$ZDOTDIR/.zshenv\" ]]; then\n",
                "  source \"$ZDOTDIR/.zshenv\"\n",
                "fi\n",
                "export ZDOTDIR=\"$TILCAYO_CONFIG_DIR\"\n",
            ),
        )?;
        std::fs::write(
            config.path().join(".zshrc"),
            concat!(
                "export ZDOTDIR=\"$TILCAYO_ORIGINAL_ZDOTDIR\"\n",
                "if [[ -r \"$ZDOTDIR/.zshrc\" ]]; then\n",
                "  source \"$ZDOTDIR/.zshrc\"\n",
                "fi\n",
                "PROMPT='%F{#f2c46d}tilcayo%f %F{#62d6ff}$%f '\n",
                "PS1=$PROMPT\n",
            ),
        )?;
        command.env("TILCAYO_ORIGINAL_ZDOTDIR", original_zdotdir);
        command.env("TILCAYO_CONFIG_DIR", config.path());
        command.env("ZDOTDIR", config.path());
        command.arg("-i");
        shell_config = Some(config);
    } else {
        command.arg("-i");
        command.env(
            "PS1",
            "\x1b[38;2;242;196;109mtilcayo\x1b[0m \x1b[38;2;98;214;255m$\x1b[0m ",
        );
    }

    Ok((command, shell_config))
}

#[cfg(unix)]
fn wait_for_pty_data(fd: std::os::fd::RawFd, alive: &AtomicBool) -> bool {
    while alive.load(Ordering::Acquire) {
        let mut descriptor = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let result = unsafe { libc::poll(&mut descriptor, 1, 50) };
        if result > 0 {
            return alive.load(Ordering::Acquire);
        }
        if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
    false
}

struct LiveTerminal {
    parser: Arc<Mutex<Parser>>,
    generation: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    reader_thread: Option<thread::JoinHandle<()>>,
    _shell_config: Option<tempfile::TempDir>,
}

impl LiveTerminal {
    fn spawn(rows: u16, cols: u16, _canned: bool) -> Result<Self, Box<dyn Error>> {
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let parser = Arc::new(Mutex::new(Parser::new(rows, cols, 2_000)));
        let generation = Arc::new(AtomicU64::new(1));
        let alive = Arc::new(AtomicBool::new(true));
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let shell_name = std::path::Path::new(&shell)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let (mut command, shell_config) = configured_shell_command(&shell, shell_name)?;
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TILCAYO_COLUMNS", cols.to_string());
        command.env("TILCAYO_ROWS", rows.to_string());
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);

        let parser_for_thread = parser.clone();
        let generation_for_thread = generation.clone();
        let alive_for_thread = alive.clone();
        #[cfg(unix)]
        let reader_fd = pair
            .master
            .as_raw_fd()
            .ok_or_else(|| io::Error::other("PTY master has no pollable descriptor"))?;
        let reader_thread = thread::spawn(move || {
            let mut buffer = [0_u8; 16 * 1024];
            loop {
                #[cfg(unix)]
                if !wait_for_pty_data(reader_fd, &alive_for_thread) {
                    break;
                }
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        if let Ok(mut parser) = parser_for_thread.lock() {
                            parser.process(&buffer[..count]);
                            generation_for_thread.fetch_add(1, Ordering::Release);
                        } else {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            alive_for_thread.store(false, Ordering::Release);
        });

        Ok(Self {
            parser,
            generation,
            alive,
            master: pair.master,
            writer,
            child,
            reader_thread: Some(reader_thread),
            _shell_config: shell_config,
        })
    }

    fn snapshot(&self) -> Screen {
        self.parser
            .lock()
            .expect("terminal parser lock poisoned")
            .screen()
            .clone()
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()
    }

    fn resize(&mut self, rows: u16, cols: u16) -> Result<(), Box<dyn Error>> {
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        self.parser
            .lock()
            .expect("terminal parser lock poisoned")
            .screen_mut()
            .set_size(rows, cols);
        self.generation.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn shutdown(&mut self) {
        // Stop the poll-driven reader first so shutdown never depends on every
        // descendant having closed its copy of the PTY slave.
        self.alive.store(false, Ordering::Release);
        #[cfg(unix)]
        {
            // The foreground job may be a different process group from the
            // shell. Hang it up before terminating the shell itself.
            if let Some(process_group) = self.master.process_group_leader() {
                unsafe {
                    libc::kill(-process_group, libc::SIGHUP);
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(thread) = self.reader_thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LiveTerminal {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn pty_dimensions(size: TerminalSize) -> (u16, u16) {
    (size.rows.max(1), size.columns.max(1))
}

fn full_placement(size: TerminalSize) -> io::Result<Placement> {
    Placement::new(0, 0, size.columns.max(1), size.rows.max(1))
}

fn encode_key(key: KeyEvent, screen: &Screen) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if key.modifiers.contains(Modifiers::ALT) {
        bytes.push(0x1b);
    }
    match key.code {
        KeyCode::Char(character) => {
            if key.modifiers.contains(Modifiers::CONTROL) && character.is_ascii() {
                bytes.push((character.to_ascii_uppercase() as u8) & 0x1f);
            } else {
                let mut encoded = [0_u8; 4];
                bytes.extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
            }
        }
        KeyCode::Enter => bytes.push(b'\r'),
        KeyCode::Tab => bytes.push(b'\t'),
        KeyCode::BackTab => bytes.extend_from_slice(b"\x1b[Z"),
        KeyCode::Backspace => bytes.push(0x7f),
        KeyCode::Esc => bytes.push(0x1b),
        KeyCode::Up => bytes.extend_from_slice(cursor_sequence(screen, b'A')),
        KeyCode::Down => bytes.extend_from_slice(cursor_sequence(screen, b'B')),
        KeyCode::Right => bytes.extend_from_slice(cursor_sequence(screen, b'C')),
        KeyCode::Left => bytes.extend_from_slice(cursor_sequence(screen, b'D')),
        KeyCode::Home => bytes.extend_from_slice(b"\x1b[H"),
        KeyCode::End => bytes.extend_from_slice(b"\x1b[F"),
        KeyCode::Insert => bytes.extend_from_slice(b"\x1b[2~"),
        KeyCode::Delete => bytes.extend_from_slice(b"\x1b[3~"),
        KeyCode::PageUp => bytes.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => bytes.extend_from_slice(b"\x1b[6~"),
        KeyCode::F(number) => bytes.extend_from_slice(function_key(number)?),
        KeyCode::Null => bytes.push(0),
        _ => return None,
    }
    Some(bytes)
}

fn cursor_sequence(screen: &Screen, final_byte: u8) -> &'static [u8] {
    match (screen.application_cursor(), final_byte) {
        (true, b'A') => b"\x1bOA",
        (true, b'B') => b"\x1bOB",
        (true, b'C') => b"\x1bOC",
        (true, b'D') => b"\x1bOD",
        (false, b'A') => b"\x1b[A",
        (false, b'B') => b"\x1b[B",
        (false, b'C') => b"\x1b[C",
        (false, b'D') => b"\x1b[D",
        _ => b"",
    }
}

fn function_key(number: u8) -> Option<&'static [u8]> {
    Some(match number {
        1 => b"\x1bOP",
        2 => b"\x1bOQ",
        3 => b"\x1bOR",
        4 => b"\x1bOS",
        5 => b"\x1b[15~",
        6 => b"\x1b[17~",
        7 => b"\x1b[18~",
        8 => b"\x1b[19~",
        9 => b"\x1b[20~",
        10 => b"\x1b[21~",
        11 => b"\x1b[23~",
        12 => b"\x1b[24~",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metrics() -> MetricsSnapshot {
        MetricsSnapshot {
            cpu: 47.5,
            cores: vec![18.0, 72.0, 43.0, 91.0, 12.0, 56.0, 34.0, 68.0],
            total_memory: 32 * 1024 * 1024 * 1024,
            used_memory: 19 * 1024 * 1024 * 1024,
            total_swap: 8 * 1024 * 1024 * 1024,
            used_swap: 2 * 1024 * 1024 * 1024,
            load: [2.14, 1.82, 1.37],
            network_receive_rate: 12_400_000.0,
            network_transmit_rate: 3_800_000.0,
            disk_read_rate: 44_000_000.0,
            disk_write_rate: 18_000_000.0,
            disk_total: 1_000_000_000_000,
            disk_used: 617_000_000_000,
            uptime: 193_428,
            processes: (0..40)
                .map(|index| ProcessMetric {
                    pid: 1_000 + index,
                    name: format!("worker-{index:02}"),
                    cpu: 78.0 / (index + 1) as f32,
                    memory: (900_000_000 / (index + 1)) as u64,
                    state: "Run".to_owned(),
                })
                .collect(),
            cpu_history: (0..80).map(|index| (index * 17 % 100) as f32).collect(),
            memory_history: (0..80).map(|index| 50.0 + (index % 12) as f32).collect(),
            receive_history: (0..80).map(|index| (index * 31 % 140) as f32).collect(),
            transmit_history: (0..80).map(|index| (index * 19 % 90) as f32).collect(),
        }
    }

    #[test]
    fn terminal_is_rendered_edge_to_edge() {
        let mut parser = Parser::new(4, 12, 0);
        parser.process(b"\x1b[38;2;121;255;192mhello\x1b[0m");
        let mut pixels = vec![0; 120 * 40 * 3];
        let mut renderer =
            TerminalRenderer::new(&TerminalFontInfo::default(), [216, 222, 218], [0, 0, 0])
                .unwrap();
        renderer.render(&mut pixels, 120, 40, parser.screen());
        assert!(pixels.iter().any(|&value| value != 0));
    }

    #[test]
    fn terminal_renders_wide_and_combining_glyphs() {
        let mut parser = Parser::new(2, 8, 0);
        parser.process("界e\u{301}".as_bytes());
        assert!(parser.screen().cell(0, 0).unwrap().is_wide());
        assert!(parser.screen().cell(0, 1).unwrap().is_wide_continuation());

        let mut pixels = vec![0; 160 * 40 * 3];
        let mut renderer =
            TerminalRenderer::new(&TerminalFontInfo::default(), [216, 222, 218], [0, 0, 0])
                .unwrap();
        renderer.render(&mut pixels, 160, 40, parser.screen());
        for character in ['e', '\u{301}'] {
            assert!(
                renderer.cache.keys().any(|key| key.character == character),
                "glyph {character:?} was not rendered"
            );
        }
        assert!(!renderer
            .cache
            .keys()
            .any(|key| key.character == '界' && key.face == 4));
        if renderer
            .system_fallbacks
            .iter()
            .any(|font| font.has_glyph('界'))
        {
            assert!(renderer
                .cache
                .keys()
                .any(|key| key.character == '界' && key.face >= 5));
        }
    }

    #[test]
    fn source_replay_animates_through_vt100() {
        let foreground = [224, 232, 240];
        let background = [12, 18, 24];
        let mut parser = Parser::new(28, 100, 0);
        let mut renderer =
            TerminalRenderer::new(&TerminalFontInfo::default(), foreground, background).unwrap();
        parser.process(b"\x1b[?1049h\x1b[2J\x1b[?25l");
        parser.process(source_replay_frame(0, 100, 28).as_bytes());
        assert!(parser.screen().contents().contains("TILCAYO SOURCE REPLAY"));
        for row in 0..28 {
            assert!(
                (0..100).any(|col| parser
                    .screen()
                    .cell(row, col)
                    .is_some_and(|cell| !cell.contents().is_empty())),
                "replay row {row} is empty"
            );
        }
        let mut first = vec![0; 800 * 450 * 3];
        renderer.render(&mut first, 800, 450, parser.screen());

        parser.process(source_replay_frame(9, 100, 28).as_bytes());
        let mut second = vec![0; first.len()];
        renderer.render(&mut second, 800, 450, parser.screen());
        assert_ne!(first, second);
    }

    #[test]
    fn monitor_and_scene_morph_fill_the_terminal() {
        let metrics = sample_metrics();
        // Forward morph, monitor, reverse morph, and restored source. All four
        // must fit in the 216 private frames available during the transition.
        for frame in [60, 100, 136, 145] {
            let mut parser = Parser::new(36, 120, 0);
            parser.process(canned_scene_frame(frame, 120, 36, &metrics).as_bytes());
            for row in 0..36 {
                assert!(
                    (0..120).any(|col| parser
                        .screen()
                        .cell(row, col)
                        .is_some_and(|cell| !cell.contents().is_empty())),
                    "scene frame {frame} row {row} is empty"
                );
            }
        }
        let monitor = system_monitor_frame(100, 120, 36, &metrics);
        assert!(monitor.contains("LIVE SYSTEM MONITOR"));
        assert!(!monitor.contains("--secret"));
    }

    #[test]
    fn live_metrics_samples_the_host() {
        let mut metrics = LiveMetrics::new();
        thread::sleep(Duration::from_millis(550));
        metrics.refresh_if_due();
        assert!(!metrics.snapshot.cores.is_empty());
        assert!(metrics.snapshot.total_memory > 0);
        assert!(!metrics.snapshot.processes.is_empty());
    }

    #[test]
    fn rupture_starts_from_the_unchanged_terminal() {
        let width = 47;
        let height = 29;
        let terminal = (0..width * height * 3)
            .map(|value| (value % 251) as u8)
            .collect::<Vec<_>>();
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let mut output = vec![0; terminal.len()];
        render_rupture(&mut output, &terminal, width, height, &logo, 0.0);
        assert_eq!(output, terminal);
    }

    #[test]
    fn rotozoom_hands_the_unchanged_terminal_to_the_tunnel() {
        let width = 31;
        let height = 17;
        let terminal = (0..width * height * 3)
            .map(|value| (value % 251) as u8)
            .collect::<Vec<_>>();
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let mut output = vec![0; terminal.len()];
        render_rotozoom(&mut output, &terminal, width, height, &logo, 1.0);
        assert_eq!(output, terminal);
        let tunnel_map = TunnelMap::new(width, height);
        render_tunnel(&mut output, &terminal, &tunnel_map, width, height, 0.0);
        assert_eq!(output, terminal);
        render_singularity_return(&mut output, &terminal, width, height, 1.0);
        assert_eq!(output, terminal);
    }

    #[test]
    fn transition_switches_between_entry_demo_and_live_terminals() {
        let width = 31;
        let height = 17;
        let entry = vec![23; width as usize * height as usize * 3];
        let demo = vec![97; entry.len()];
        let live = vec![181; entry.len()];
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let tunnel_map = TunnelMap::new(width, height);
        let mut output = vec![0; entry.len()];

        render_transition(
            &mut output,
            &entry,
            &demo,
            &live,
            &tunnel_map,
            width,
            height,
            &logo,
            2.0,
        );
        assert_eq!(output, entry);

        render_transition(
            &mut output,
            &entry,
            &demo,
            &live,
            &tunnel_map,
            width,
            height,
            &logo,
            15.0,
        );
        assert_eq!(output, demo);

        render_transition(
            &mut output,
            &entry,
            &demo,
            &live,
            &tunnel_map,
            width,
            height,
            &logo,
            TRANSITION_SECONDS,
        );
        assert_eq!(output, live);
    }

    #[test]
    fn every_transition_beat_renders() {
        let width = 160;
        let height = 90;
        let terminal = vec![24; width as usize * height as usize * 3];
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let tunnel_map = TunnelMap::new(width, height);
        let mut output = vec![0; terminal.len()];
        for time in [
            0.0, 1.0, 2.0, 4.9, 5.0, 6.9, 7.0, 14.9, 15.0, 24.9, 25.0, 30.0, 30.9, 31.0, 33.9,
        ] {
            render_transition(
                &mut output,
                &terminal,
                &terminal,
                &terminal,
                &tunnel_map,
                width,
                height,
                &logo,
                time,
            );
            assert!(output.iter().any(|&value| value != 0));
        }
    }

    #[test]
    #[ignore = "writes visual review frames under target/storyboard"]
    fn dump_storyboard_frames() {
        let width = 800;
        let height = 450;
        let mut parser = Parser::new(28, 100, 0);
        parser.process(
            b"\x1b[38;2;242;196;109mtilcayo\x1b[0m ~/dev/tilcayo\r\n$ cargo run --release\r\n\r\ncompiling framebuffer...\r\nready.\r\n$ _",
        );
        let mut terminal = vec![0; width as usize * height as usize * 3];
        let mut renderer =
            TerminalRenderer::new(&TerminalFontInfo::default(), [216, 222, 218], [0, 0, 0])
                .unwrap();
        renderer.render(&mut terminal, width, height, parser.screen());
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let tunnel_map = TunnelMap::new(width, height);
        let directory = std::path::Path::new("target/storyboard");
        std::fs::create_dir_all(directory).unwrap();
        image::save_buffer(
            directory.join("00-terminal.png"),
            &terminal,
            width,
            height,
            image::ColorType::Rgb8,
        )
        .unwrap();
        let mut canned = Parser::new(28, 100, 0);
        canned.process(b"\x1b[?1049h\x1b[2J\x1b[?25l");
        canned.process(source_replay_frame(20, 100, 28).as_bytes());
        let mut canned_pixels = vec![0; terminal.len()];
        renderer.render(&mut canned_pixels, width, height, canned.screen());
        image::save_buffer(
            directory.join("00-canned.png"),
            &canned_pixels,
            width,
            height,
            image::ColorType::Rgb8,
        )
        .unwrap();
        for (name, time) in [
            ("03-rupture-canned", 3.8),
            ("04-breakthrough-canned", 4.8),
            ("07-curl-canned", 15.8),
            ("09-starfield-canned", 28.0),
            ("10-singularity-canned", 30.9),
        ] {
            let mut pixels = vec![0; terminal.len()];
            render_transition(
                &mut pixels,
                &terminal,
                &canned_pixels,
                &terminal,
                &tunnel_map,
                width,
                height,
                &logo,
                time,
            );
            image::save_buffer(
                directory.join(format!("{name}.png")),
                &pixels,
                width,
                height,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
        let metrics = sample_metrics();
        for (name, frame) in [("00-morph", 120), ("00-monitor", 160)] {
            let mut screen = Parser::new(28, 100, 0);
            screen.process(canned_scene_frame(frame, 100, 28, &metrics).as_bytes());
            let mut pixels = vec![0; terminal.len()];
            renderer.render(&mut pixels, width, height, screen.screen());
            image::save_buffer(
                directory.join(format!("{name}.png")),
                &pixels,
                width,
                height,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
        for (name, time) in [
            ("01-glitch", 1.2),
            ("02-impacts", 2.4),
            ("03-rupture", 3.8),
            ("04-breakthrough", 4.8),
            ("05-lockup", 5.8),
            ("06-rotozoom", 11.0),
            ("07-curl", 15.8),
            ("08-accelerating-tunnel", 22.0),
            ("09-starfield", 27.5),
            ("10-tunnel-drain", 29.0),
            ("11-singularity-collapse", 30.0),
            ("12-singularity", 30.9),
            ("13-flash-return", 31.3),
        ] {
            let mut output = vec![0; terminal.len()];
            render_transition(
                &mut output,
                &terminal,
                &canned_pixels,
                &terminal,
                &tunnel_map,
                width,
                height,
                &logo,
                time,
            );
            image::save_buffer(
                directory.join(format!("{name}.png")),
                &output,
                width,
                height,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
    }

    #[test]
    #[ignore = "release-mode framebuffer stage benchmark"]
    fn profile_render_stages() {
        let width = std::env::var("TILCAYO_PROFILE_WIDTH")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1920_u32);
        let height = std::env::var("TILCAYO_PROFILE_HEIGHT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1080_u32);
        let iterations = std::env::var("TILCAYO_PROFILE_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(5_u32);
        let length = width as usize * height as usize * 3;
        let terminal = (0..length)
            .map(|index| hash_i32(index as i32) as u8)
            .collect::<Vec<_>>();
        let live = (0..length)
            .map(|index| hash_i32(index as i32 ^ 0x51f2) as u8)
            .collect::<Vec<_>>();
        let mut output = vec![0; length];
        let logo = image::load_from_memory(LOGO_PNG).unwrap().into_rgba8();
        let map_started = Instant::now();
        let tunnel_map = TunnelMap::new(width, height);
        let map_elapsed = map_started.elapsed();

        macro_rules! measure {
            ($name:literal, $body:expr) => {{
                let started = Instant::now();
                for _ in 0..iterations {
                    std::hint::black_box($body);
                }
                eprintln!(
                    "{:<28} {:>8.2} ms/frame",
                    $name,
                    started.elapsed().as_secs_f64() * 1_000.0 / f64::from(iterations)
                );
            }};
        }

        eprintln!("\n{width}x{height}, {iterations} iterations per stage");
        eprintln!(
            "tunnel map build             {:>8.2} ms ({:.1} MiB)",
            map_elapsed.as_secs_f64() * 1_000.0,
            tunnel_map.texels.len() as f64 * std::mem::size_of::<TunnelTexel>() as f64
                / (1024.0 * 1024.0),
        );
        measure!(
            "glitch",
            render_glitch(&mut output, &terminal, width, height, 0.62)
        );
        measure!(
            "intact knocks",
            render_rupture(&mut output, &terminal, width, height, &logo, 0.40)
        );
        measure!(
            "shatter",
            render_rupture(&mut output, &terminal, width, height, &logo, 0.72)
        );
        measure!(
            "rotozoom",
            render_rotozoom(&mut output, &terminal, width, height, &logo, 0.55)
        );
        for progress in [0.0_f32, 0.05, 0.10, 0.15, 0.20, 0.25, 0.30] {
            let started = Instant::now();
            for _ in 0..iterations {
                render_tunnel(&mut output, &terminal, &tunnel_map, width, height, progress);
                std::hint::black_box(output[0]);
            }
            eprintln!(
                "tunnel p={progress:<14.2} {:>8.2} ms/frame",
                started.elapsed().as_secs_f64() * 1_000.0 / f64::from(iterations)
            );
        }
        measure!(
            "tunnel midpoint",
            render_tunnel(&mut output, &terminal, &tunnel_map, width, height, 0.50)
        );
        measure!(
            "tunnel accelerated",
            render_tunnel(&mut output, &terminal, &tunnel_map, width, height, 0.95)
        );
        for progress in [0.0_f32, 0.04, 0.08, 0.12, 0.18, 0.24, 0.32] {
            let started = Instant::now();
            for _ in 0..iterations {
                render_singularity_approach(
                    &mut output,
                    &terminal,
                    &tunnel_map,
                    width,
                    height,
                    progress,
                );
                std::hint::black_box(output[0]);
            }
            eprintln!(
                "singularity p={progress:<10.2} {:>8.2} ms/frame",
                started.elapsed().as_secs_f64() * 1_000.0 / f64::from(iterations)
            );
        }
        measure!(
            "singularity midpoint",
            render_singularity_approach(&mut output, &terminal, &tunnel_map, width, height, 0.48,)
        );
        measure!(
            "singularity consumed",
            render_singularity_approach(&mut output, &terminal, &tunnel_map, width, height, 0.66,)
        );
        measure!(
            "return flash",
            render_singularity_return(&mut output, &live, width, height, 0.20)
        );

        let rows = 60;
        let cols = 200;
        let mut parser = Parser::new(rows, cols, 0);
        parser.process(source_replay_frame(72, cols.into(), rows.into()).as_bytes());
        let mut renderer =
            TerminalRenderer::new(&TerminalFontInfo::default(), [216, 222, 218], [0, 0, 0])
                .unwrap();
        measure!(
            "terminal raster",
            renderer.render(&mut output, width, height, parser.screen())
        );
    }

    #[test]
    #[ignore = "dedicated Samply workload for the expensive singularity entry"]
    fn profile_singularity_entry_hot_loop() {
        let width = std::env::var("TILCAYO_PROFILE_WIDTH")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3840_u32);
        let height = std::env::var("TILCAYO_PROFILE_HEIGHT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(2160_u32);
        let iterations = std::env::var("TILCAYO_PROFILE_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(200_u32);
        let progress = std::env::var("TILCAYO_PROFILE_PROGRESS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.12_f32);
        let length = width as usize * height as usize * 3;
        let terminal = (0..length)
            .map(|index| hash_i32(index as i32) as u8)
            .collect::<Vec<_>>();
        let tunnel_map = TunnelMap::new(width, height);
        let mut output = vec![0; length];
        let started = Instant::now();
        for _ in 0..iterations {
            render_singularity_approach(
                &mut output,
                &terminal,
                &tunnel_map,
                width,
                height,
                progress,
            );
            std::hint::black_box(output[0]);
        }
        eprintln!(
            "\nsingularity {width}x{height} p={progress:.2}: {:.2} ms/frame",
            started.elapsed().as_secs_f64() * 1_000.0 / f64::from(iterations)
        );
    }

    #[test]
    #[ignore = "dedicated Samply workload for the expensive tunnel curl"]
    fn profile_tunnel_curl_hot_loop() {
        let width = std::env::var("TILCAYO_PROFILE_WIDTH")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3840_u32);
        let height = std::env::var("TILCAYO_PROFILE_HEIGHT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(2160_u32);
        let iterations = std::env::var("TILCAYO_PROFILE_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(160_u32);
        let progress = std::env::var("TILCAYO_PROFILE_PROGRESS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.15_f32);
        let length = width as usize * height as usize * 3;
        let terminal = (0..length)
            .map(|index| hash_i32(index as i32) as u8)
            .collect::<Vec<_>>();
        let tunnel_map = TunnelMap::new(width, height);
        let mut output = vec![0; length];
        let started = Instant::now();
        for _ in 0..iterations {
            render_tunnel(&mut output, &terminal, &tunnel_map, width, height, progress);
            std::hint::black_box(output[0]);
        }
        eprintln!(
            "\ntunnel {width}x{height} p={progress:.2}: {:.2} ms/frame",
            started.elapsed().as_secs_f64() * 1_000.0 / f64::from(iterations)
        );
    }

    #[test]
    fn spawned_terminal_stays_alive() {
        let mut terminal = LiveTerminal::spawn(20, 80, false).unwrap();
        thread::sleep(Duration::from_millis(250));
        let status = terminal.child.try_wait().unwrap();
        assert!(
            terminal.is_alive(),
            "child={status:?} screen={:?}",
            terminal.snapshot().contents()
        );
        terminal.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_does_not_wait_for_background_pty_holders() {
        let mut terminal = LiveTerminal::spawn(20, 80, false).unwrap();
        terminal
            .write(b"sleep 30 & printf 'TILCAYO_BACKGROUND_%s\\n' READY\r")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !terminal
            .snapshot()
            .contents()
            .contains("TILCAYO_BACKGROUND_READY")
        {
            assert!(
                Instant::now() < deadline,
                "background command did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let started = Instant::now();
        terminal.shutdown();
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn control_keys_and_cursor_modes_are_encoded() {
        let mut parser = Parser::new(4, 12, 0);
        let control_c = KeyEvent::new(KeyCode::Char('c'), Modifiers::CONTROL);
        assert_eq!(encode_key(control_c, parser.screen()), Some(vec![3]));
        parser.process(b"\x1b[?1h");
        let up = KeyEvent::new(KeyCode::Up, Modifiers::NONE);
        assert_eq!(encode_key(up, parser.screen()), Some(b"\x1bOA".to_vec()));
        let f12 = KeyEvent::new(KeyCode::F(12), Modifiers::NONE);
        assert_eq!(encode_key(f12, parser.screen()), Some(b"\x1b[24~".to_vec()));
    }
}
