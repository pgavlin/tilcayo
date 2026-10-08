# Tilcayo visual showcase

## Concept: the terminal breaks containment

A demoscene-style showcase that begins as a convincing, full-screen terminal emulator and transforms into a graphical demo. The transition should feel as though the demo was latent inside the terminal rather than like a cut between two applications.

The terminal is graphical from the first frame. A real child shell runs in a PTY and emits ANSI output; the showcase parses that output into a terminal screen model and renders the model edge-to-edge into a full-resolution Tilcayo framebuffer. “Ordinary terminal” describes what the user sees and can interact with, not the rendering path.

There is no host-cell-to-framebuffer capture, fake system console, dashboard, window frame, or GUI chrome. The same framebuffer that renders the live terminal becomes unstable, shakes under repeated impacts, shatters across the entire screen, reveals the Tilcayo logo, and transforms into the demo.

See [`examples/terminal-showcase/STORYBOARD.md`](examples/terminal-showcase/STORYBOARD.md) for the editable shot-by-shot plan.

## Broad sequence

1. **Ordinary terminal** — a live, interactive shell rendered across the full framebuffer.
2. **First anomalies** — stale cells, row offsets, cursor echoes, and RGB-separated glyphs.
3. **Impacts** — the intact terminal pane shakes under escalating blows from behind.
4. **Shatter** — the complete terminal framebuffer splits into terminal-textured glass debris.
5. **Logo breakthrough** — the Tilcayo mark flies through the collapsing pane and settles briefly.
6. **Portal** — logo edges, terminal rows, and glyph particles become the first demo effect.
7. **Main demo** — a compact sequence of connected classic effects.

## Technical shape

The flagship implementation is the separate `examples/terminal-showcase` package so its PTY and terminal-emulation dependencies do not burden Tilcayo itself. It should:

- spawn a real interactive child shell in a PTY;
- parse ANSI output into an in-memory terminal screen;
- route keyboard input and paste back to the PTY;
- render the terminal at the terminal viewport's reported pixel dimensions;
- cover the viewport edge-to-edge with no application chrome;
- keep the child process alive throughout the transition and demo;
- apply effects to terminal cells, glyph masks, row layers, colors, and cursor state;
- use completion-paced rendering and resize the child PTY with the viewport;
- reserve Control-] for leaving the demo.

The terminal emulator and the demo are one renderer. This removes the need to imitate the host font or conceal a rendering-path handoff and lets glitches begin subtly inside otherwise normal terminal output.

## Art direction checkpoint

Before building the full effect sequence, establish three static styleframes:

1. the ordinary full-screen framebuffer terminal;
2. peak shatter with terminal-textured shards displaced across the full screen;
3. the logo fully through the screen at the entrance to the demo.

The styleframes should settle:

- the terminal font, metrics, palette, and cursor;
- the logo design;
- full-screen shatter geometry and shard trajectories;
- chromatic-fringe and glow treatment;
- the first effect visible through or behind the logo.

## Implementation order

1. Replace the prototype's host-ANSI opening and framed GUI with an edge-to-edge framebuffer terminal.
2. Render at the viewport's native reported pixel dimensions.
3. Complete essential terminal behavior and input forwarding.
4. Produce and approve the three styleframes.
5. Implement deterministic timeline and development scrubbing.
6. Add cell- and row-aware glitch primitives.
7. Build the rupture and reusable logo mask.
8. Transform the logo into the first demo effect.
9. Add completion pacing, resize handling, capability fallbacks, and diagnostics.
10. Tune timing and remove effects that do not strengthen the transformation.
