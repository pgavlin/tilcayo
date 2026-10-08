# tilcayo

[![CI](https://github.com/pgavlin/tilcayo/actions/workflows/ci.yml/badge.svg)](https://github.com/pgavlin/tilcayo/actions/workflows/ci.yml)

Tilcayo is a low-level terminal GUI runtime built around the
[Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/).
It owns terminal input, graphics output, and session lifecycle while leaving
rendering, widgets, and application policy to its caller. Tilcayo currently
targets Unix-like systems with POSIX terminal and shared-memory APIs.

It provides:

- immutable packed-RGB frames and output-space damage rectangles;
- damage clipping, coalescing, bounding-box reduction, and full-frame promotion;
- a stable Kitty image updated with animation-frame rectangle replacement when supported;
- full-image replacement on terminals limited to baseline Kitty graphics;
- verified POSIX shared-memory and temporary-file transfers for local updates;
- direct transfer with adaptive zlib compression when local media are unavailable;
- capability probing for graphics extensions, including transient image hints, with fragmented-reply parsing and preservation of concurrent startup input;
- optional Kitty logical-DPI, active-font, and default-color discovery for matching terminal UI;
- raw mode, alternate-screen, keyboard, mouse, focus, paste, and resize setup;
- a bounded terminal event reader that coalesces adjacent pointer motion;
- pixel-pointer mapping through the image placement;
- OSC 52 clipboard output;
- placement snapshots coupled atomically to latest-frame mailbox submissions;
- coalesced presentation completions for explicit backpressure;
- pollable input, completion, failure, and shutdown wakeups; and
- terminal restoration, presentation statistics, and observer hooks.

```rust,no_run
use std::{io, sync::Arc};
use tilcayo::{Event, Frame, Rect, Runtime, RuntimeConfig};

let runtime = Runtime::enter(RuntimeConfig::default())?;
let size = runtime.capabilities().size;
let (width, height) = (
    u32::from(size.width_px.unwrap_or(640)),
    u32::from(size.height_px.unwrap_or(480)),
);
let pixels = Arc::<[u8]>::from(vec![0_u8; width as usize * height as usize * 3]);
let frame = Frame::rgb(
    1,
    width,
    height,
    width as usize * 3,
    pixels,
    vec![Rect::full(width, height)],
)?;
runtime.submit(frame).map_err(|_| io::Error::other("runtime stopped"))?;

if let Event::Paste(text) = runtime.next_event()? {
    let _pasted_text = text;
}
runtime.shutdown()?;
# Ok::<(), io::Error>(())
```

`Runtime` performs capability probing before starting its event reader and owns
normal graphics and control writes thereafter. When Kitty answers its
`dpi_x`/`dpi_y` terminal queries, `runtime.capabilities().logical_dpi` exposes
that logical UI/font DPI; it is not necessarily the monitor's physical DPI.
Kitty's reported active PostScript font names and point size are available in
`runtime.capabilities().font`; callers must resolve those names to local font
files and provide a fallback when the terminal is on another host. OSC 10/11
responses are exposed through `runtime.capabilities().colors` for matching the
terminal's default foreground and background.
Lower-level presenter, transport, and event-reader components remain public for
custom integrations. A completed presentation means that the entire command
was written and flushed where required; it is not a display acknowledgement
from the terminal.

## Examples

Run a resize-aware RGB gradient:

```sh
cargo run --release --example gradient
```

Run a damage-tracked mouse painting demo:

```sh
cargo run --release --example paint
```

Run the completion-paced, source-derived AMICUS Boing Ball demo:

```sh
cargo run --release --example boing_ball
```

Inspect damage planning, presentation pacing, and mailbox replacement:

```sh
cargo run --release --example damage_lab
```

Play an MP4 with timestamp-paced video and audio:

```sh
cargo run --release --manifest-path examples/mp4-player/Cargo.toml -- path/to/video.mp4
```

The player is a separate package so its native multimedia dependencies do not
burden Tilcayo itself. It links to FFmpeg through `ffmpeg-next`, decodes audio
and video in-process, sends audio through Rodio, and uses the consumed audio
position as the video clock. Install FFmpeg development libraries first
(`brew install ffmpeg` on macOS; distribution FFmpeg development packages on
Linux). Decoding is bounded, late video frames are dropped, and resolution
defaults to a maximum of 1280×720. Pass `--no-audio` for video-only playback or
run with `--help` for sizing options.

In any example, press `q` or Escape to exit. In the painting demo, drag with
the mouse to draw, use different mouse buttons for different colors, and press
`c` to clear the canvas. In the Boing Ball demo, press Space to pause or `r`
to restart the animation. Its 320×216 indexed framebuffer, wireframe room,
faceted ball, palette cycling, and fixed-step physics follow the analyzed AMICUS
Disk 9 variant; see [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md) for
credits. In the damage lab, use `1`–`4` to select sparse, bounding, full-frame,
or many-rectangle damage; `p` toggles completion pacing, `d` toggles damage
outlines, Space pauses, and `r` resets. In the MP4 player, press Space to pause
or resume playback.

## License

Tilcayo is licensed under the [MIT License](LICENSE).
