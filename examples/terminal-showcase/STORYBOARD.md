# Terminal Showcase Storyboard

Working storyboard for review. Add comments beneath any **Notes** heading, reject whole beats, or change timings directly.

## Ground rules

- The opening is a real, interactive terminal emulator rendered edge-to-edge into a Tilcayo framebuffer.
- “Ordinary terminal” describes its appearance and behavior, not the host terminal's rendering path.
- ANSI output comes from a real child PTY, is parsed by the demo, and is rendered into the framebuffer from the first frame.
- There is no dashboard, window frame, fake diagnostic console, GUI chrome, or host-cell-to-graphics handoff.
- The child PTY remains alive throughout the entire sequence.
- Glitches act directly on the terminal framebuffer's rows, cells, glyphs, and colors rather than looking like a generic video filter.
- The logo reveal is the transition into the demo, not merely a title card between scenes.

> **Notes:**
>

## Overall timeline

Times below are relative to the graphical transition trigger. Before the trigger, the ordinary framebuffer terminal remains fully interactive. The shell opens directly with a gold `tilcayo` prompt. The first three submitted Enter keys go to the PTY normally; the third starts the transition. A 20-second maximum interactive window starts the transition automatically if the third Enter never arrives. The real terminal remains visibly live through the glitch and knocking buildup, then freezes only when the glass begins to shatter.

| Transition time | Beat | Purpose |
|---:|---|---|
| Before +0:00 | Ordinary terminal | Establish authenticity and allow interaction |
| +0:00–+0:02 | Escalating glitches | Shift rows, split RGB channels, and introduce a moving tear |
| +0:02–+0:05 | Impacts and full-screen shatter | Shake the terminal pane, explode it into terminal-textured glass, and expose the lockup |
| +0:05–+0:07 | Logo hold | Let the resolved dark lockup settle and breathe |
| +0:07–+0:15 | Forward rotozoom | Rotate and zoom the private source-replay terminal while the logo zooms over it |
| +0:15–+0:25 | Accelerating cylindrical tunnel | Curl the terminal around the camera, accelerate, and stretch its rows into speed bands |
| +0:25–+0:31 | Starfield singularity | Reveal a starfield, contract the tunnel, and grow the central light only until it consumes the final ring |
| +0:31–+0:34 | Flash return | Discharge immediately at consumption and cut through the flash to the unobscured live PTY |
| After +0:34 | Ordinary terminal | Continue with the same still-running PTY session |

As the transition starts, the showcase freezes the user's current framebuffer for the breakthrough and starts an isolated in-memory VT containing the embedded source replay. The private replay morphs into the live system monitor for the tunnel and reverses that morph before the singularity. Meanwhile, the real PTY remains alive and continues parsing output behind the animation, ready for the return flash.

> **Notes:**
>

---

## Frame 1 — An ordinary terminal

**Time:** Before the transition trigger

The screen is a normal-looking full-screen shell, but every pixel is already rendered by the demo into a full-resolution Tilcayo framebuffer. A real child PTY produces ANSI output, the built-in terminal emulator parses it, and the framebuffer renderer draws the resulting cells. The user can type, run commands, paste text, and move the cursor.

There is no banner, scripted boot log, canned command output, or injected trigger command. Bash and zsh retain their normal user startup files, aliases, functions, and keybindings; the showcase applies the compact gold `tilcayo` PS1 after startup. The shell otherwise behaves like an ordinary terminal until the third submitted Enter—or the 20-second deadline—starts the transition.

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│                                                                              │
│  ~/dev/tilcayo  showcase                                                     │
│  $ _                                                                         │
│                                                                              │
│                     LIVE PTY + ANSI PARSER                                   │
│                     FULL-SCREEN FRAMEBUFFER                                  │
│                                                                              │
└──────────────────────────────────────────────────────────────────────────────┘
```

**Motion:** Only genuine terminal activity and cursor blinking.

**Audio:** None.

> **Notes:**
>

---

## Frame 2 — The terminal misses a beat

**Time:** +0:00–+0:01

The first anomalies are small enough to be mistaken for terminal trouble:

- one row shifts horizontally for a single refresh;
- a cursor echo appears several cells away;
- one colored prompt fragment separates into red, green, and blue copies;
- a thin horizontal line briefly fails to update;
- a handful of cells retain stale content.

There is no rendering-path handoff. The same framebuffer renderer that has drawn the terminal from the beginning starts retaining, offsetting, recoloring, and displacing its own cell output. The composition and cursor position do not otherwise change.

```text
  ~/dev/tilcayo  showca|se
  $ echo hello          |        <- narrow sync tear
                         \__ displaced row fragment
```

**Motion:** Sparse, abrupt, and short. No continuous VHS overlay.

**Audio:** None; timing and visual rhythm must carry the beat.

> **Notes:**
>

---

## Frame 3 — Blows from behind

**Time:** +0:02–+0:03.5

The glitches snap into a physical rhythm as something begins striking the display from behind:

- the complete terminal image kicks as one rigid glass pane;
- four short blows arrive progressively faster and harder;
- each blow has a sharp directional kick and a brief high-frequency ring-down;
- the hardest impacts briefly separate the RGB channels without warping glyphs;
- the pane remains intact through the first three blows.

There is no rubber-sheet bulge or local lens. Readable terminal content between impacts makes the final structural failure feel abrupt.

**Motion:** Escalating, percussive screen shake followed by the breakthrough blow.

**Audio:** None.

> **Notes:**
>

---

## Frame 4 — The rupture

**Time:** +0:03.5–+0:05

The fourth impact shatters the entire framebuffer at once. It is not initially obvious that a logo is behind it.

Terminal content reacts physically:

- the fourth rigid-screen impact initiates the break with no preceding bulge;
- the intact pane fails abruptly in roughly half a second rather than slowly peeling apart;
- complementary triangle pairs initially reconstruct the complete framebuffer, then separate into cracks across the whole display;
- every region of the terminal becomes a large textured shard, retaining its original glyphs and colors as it grows toward the viewer and accelerates radially away with visible motion trails;
- fracture opening and debris travel use separate timing: the pane fails immediately, while shards continue moving and fade completely through the cut to the clean logo hold;
- black depth and the dim logo appear through the growing aperture;
- torn edges emit white light with cyan and magenta fringes;
- short branches extend from the main fracture into the terminal sheets.

The live terminal can continue producing output underneath the effect, but the disturbance dominates the image.

```text
  terminal text terminal te     xt terminal text terminal
  terminal text termina       l text terminal text terminal
  terminal text termi    /\     nal text terminal text
  --------------------- /  \ -------------------------------
                        LIGHT
```

**Motion:** Directional and forceful. Debris should move away from the logo's eventual silhouette.

**Audio:** None.

> **Notes:**
>

---

## Frame 5 — Logo breakthrough

**Time:** +0:05–+0:07

The Tilcayo logo punches through the rupture and occupies the center of the full screen.

Implemented reveal order:

1. a dim silhouette becomes visible through the propagating aperture;
2. the opening widens while terminal-derived fragments stream away;
3. white torn edges and cyan/magenta fringes define the fracture depth;
4. the full-color lockup scales forward through the terminal plane;
5. a foreground logo layer takes over near the end of the rupture;
6. the complete lockup settles into the logo hold.

The logo should feel heavy and dimensional even if rendered as a flat mask. Displacement, occlusion, debris, and timing provide the sense of depth.

```text
               t  e  r  m  i  n  a  l     debris

                         T I L C A Y O
                      =================

            glyphs  .  :  *  +  *  :  .  glyphs
```

**Logo treatment:** Use `assets/brand/lockup-dark` as the reveal artwork. It already contains the transition's visual grammar: terminal/ASCII texture above the pale scan line, solid ochre geometry below it, and a cat mark that moves from pixel construction into smooth illustration. `logo.ans` provides a terminal-native source state; `lockup-dark.svg` is the authoritative resolved state, with `lockup-dark.png` available as a raster reference. Preserve the complete dark lockup rather than substituting the light lockup or icon during the main reveal.

**Motion:** The wordmark flies forward immediately after the pane fails, with a fast entrance, slight overshoot, then one confident settle.

**Audio:** None. Use a strong visual hold to give the impact room to land.

> **Notes — especially preferred logo direction:**
>

---

## Frame 6 — The logo becomes a portal

**Time:** +0:07–+0:31

Do not fade from the logo to an unrelated effect. Transform existing elements into the first demo scene:

- glyph debris accelerates into a starfield;
- logo edges stretch toward a vanishing point;
- the camera moves through a letter opening or through the center of the mark;
- terminal rows become perspective grid lines;
- the ANSI palette expands into saturated demo colors;
- chromatic trails turn into copper bars or tunnel bands.

The terminal should remain visually traceable during the transformation, then finally disappear as the camera passes through the logo.

**Effect options:**

1. **Cylindrical terminal tunnel into singularity — selected.** The live terminal first rotozooms beneath the lockup while the logo zooms in and back out. The exact final rotozoom frame then bends continuously into a cylinder by deforming its texture coordinates rather than dissolving to a second image. Columns wrap around its circumference and rows recede toward the vanishing point. Forward velocity accelerates nonlinearly, stretching terminal rows into speed bands. A dense starfield appears beyond the tunnel as the complete cylinder contracts into an expanding warm-white singularity.
2. **Glyph starfield into copper horizon.** Detached characters accelerate into stars while horizontal cell rows flatten into copper bars and a perspective grid. This reads immediately as classic demoscene, but is less specific to Tilcayo.
3. **Logo feedback/kaleidoscope.** Fragments of the stand-in wordmark repeat, rotate, and feed back into a radial pattern before melting into plasma. Visually forceful, though potentially less legible.
4. **Live-terminal extrusion.** Every terminal cell gains depth and the screen folds into a city or canyon; the camera dives between rows of live text. Technically and thematically strong, but more expensive to build well.
5. **Vector wireframe world.** Rupture edges simplify into vectors, producing a wireframe tunnel or landscape. Clean and performant, but needs a distinctive palette to avoid feeling generic.

> **Notes / selected option:**
>

---

## Frame 7 — Singularity and restoration

**Time:** +0:25–+0:34

The camera does not reverse. It accelerates through the cylindrical tunnel until terminal rows stretch into long radial bands. A dense, subtly expanding starfield appears behind it. The complete cylindrical projection then contracts around its own center while its terminal texture continues flowing forward. At the same time, a warm-white singularity expands over the innermost wall, progressively swallowing the tunnel until no rings remain. The starfield remains visible through the final contraction.

As soon as the final tunnel ring enters the enlarged singularity, it discharges as a warm full-screen flash with no intervening hold. The flash conceals a direct cut back to the latest framebuffer from the same still-running PTY; as it decays, the terminal is already live and unobscured. Because the replay exists only in a private in-memory VT, the flash reveals exactly what the user's session currently contains—a shell prompt, editor, monitor, REPL, or the result of a process that exited during the animation.

> **Notes:**
>

---

## Interaction during the storyboard

Implemented control:

- **Control-]:** emergency exit at all times.

All supported keyboard input and pasted text continue flowing to the live child PTY during the opening glitches and knocks. Once the framebuffer freezes for the shatter, ordinary input is suppressed so the obscured interactive program cannot be controlled accidentally. Input resumes after the return flash.

> **Notes:**
>

## Recorded decisions

1. **Logo:** Use the completed `assets/brand/lockup-dark` artwork for the main reveal. Treat `lockup-dark.svg` as authoritative and `logo.ans` as its terminal-native precursor. Do not switch to the light lockup or icon for the reveal.
2. **Trigger:** Interaction-driven with a maximum wait. Start at the gold `tilcayo` prompt, forward three submitted Enter keys normally, and begin the knocking transition on the third. If the third Enter does not arrive within 20 seconds, begin automatically against the current live terminal. Keep rendering the live PTY through the opening glitches and freeze its framebuffer only at the first shatter frame.
3. **Terminal content:** Start the user's arbitrary interactive shell immediately. At the graphical trigger, preserve its framebuffer for the breakthrough and create a separate in-memory VT for the full-screen replay of Tilcayo sources embedded in the binary. The private replay morphs the source rows into a live gtop-style host monitor for the tunnel and reverses the morph without injecting any command or control sequence into the user's PTY. Host metrics come from the compiled-in `sysinfo` library; process rows omit command arguments and paths. The real PTY keeps running behind the animation, and the return flash reveals its latest state rather than the replay.
4. **Shatter geometry:** The final impact tessellates the complete framebuffer into complementary terminal-textured triangles. Every part of the pane flies outward; the effect is full-screen and aspect-independent rather than a central directional tear.
5. **First demo effect:** Rotozoom the live terminal beneath the zooming lockup, curl it into a cylindrical terminal-textured tunnel, accelerate until its texture stretches, reveal a starfield, drain the complete tunnel directly into a glowing singularity, and flash back to the PTY.
6. **Return:** Yes. Reconstruct the terminal from the demo's final geometry and return to the same still-running PTY session.
7. **Audio:** Not in scope.

> **Additional notes:**
>
