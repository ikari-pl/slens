# slens

Glasses-free 3D on the **Acer Predator SpatialLabs View 27 (PSV27-2)** without the
vendor's Windows runtime. `slens` switches the monitor's lens, reads its factory
calibration, follows the viewer's eyes with the built-in stereo camera, and weaves a left
and a right image into one frame so that each eye sees only its own.

Unaffiliated with Acer, Dimenco or Leia; their names are used only to describe
compatibility.

- [Status](#status)
- [Use](#use)
- [How it works](#how-it-works)
  - [The lens](#1-the-lens)
  - [The lens board and its protocol](#2-the-lens-board-and-its-protocol)
  - [Factory calibration](#3-factory-calibration)
  - [Weaving: the phase of every subpixel](#4-weaving-the-phase-of-every-subpixel)
  - [From phase to colour](#5-from-phase-to-colour)
  - [Finding the eyes](#6-finding-the-eyes)
  - [Predicting where the eyes will be](#7-predicting-where-the-eyes-will-be)
  - [The display path on macOS](#8-the-display-path-on-macos)
  - [One frame, end to end](#9-one-frame-end-to-end)
- [Measured results](#measured-results)
- [Development](#development)
- [Credits](#credits)

## Status

| Part | State |
|---|---|
| Lens on/off over USB | Works on macOS; tested on one PSV27-2 |
| Factory calibration (lens, maps, camera) | Read from the board and checked |
| Weaving | Test patterns with a 3D scene; full-screen, 60 Hz, on macOS |
| Eye tracking | Built-in stereo camera with an open face model; macOS only so far |
| Showing your own content (games, video, desktop) | Not yet |

The code outside `macos.rs` files is meant to be portable to Linux and Windows but has
not been run there.

## Use

```sh
cargo build --release
./target/release/slens list     # attached lens boards
./target/release/slens info     # firmware and state
./target/release/slens status   # is the lens on?
./target/release/slens on       # 3D lens on (no woven picture by itself)
./target/release/slens off      # 2D

./target/release/slens track                 # print where your eyes are
./target/release/slens pattern --track       # woven test patterns that follow you
./target/release/slens pattern --eye 0,5,65  # ...or for a fixed eye position, in cm
```

Keys in `pattern`: `1` red/blue, `2` white/black, `3` depth scene, `4` phase slices,
`5` vernier (click the bright bar with one eye closed, `e` switches eyes); arrows and
`-`/`=` move the eye position; `[` `]` phase offset; `d`/`D` display delay; `p`/`P`
pitch; `l`/`L` slant; `s` swaps the eyes; `r` resets; Escape quits. The lens is switched
off and the display mode restored on every normal way out.

Requirements:

- The monitor's **USB data cable** must be connected to this computer; the video cable
  alone is not enough.
- macOS: HDR must be off for the panel (`pattern` refuses to run otherwise), and the
  terminal needs camera permission for `track` and `--track`.
- Device serials and chip IDs are hidden unless you pass `--show-ids`.
- `track --record FILE` saves raw camera frames, which show your face and your room. Keep
  them private.

On Linux (untested), building needs the libudev headers. ModemManager may probe the port
with its own commands, so tell it to keep away with a udev rule:

```
ATTRS{idVendor}=="354b", ATTRS{idProduct}=="0116", ENV{ID_MM_DEVICE_IGNORE}="1"
```

## How it works

```mermaid
flowchart LR
    subgraph Monitor["PSV27-2"]
        board["Lens board<br/>USB serial"]
        cam["Stereo camera<br/>1280×480 @ 60 Hz"]
        panel["4K panel<br/>+ switchable lens"]
    end
    subgraph slens
        core["slens-core<br/>protocol, login,<br/>calibration"]
        track["slens-track<br/>face model, stereo,<br/>triangulation"]
        render["slens-render<br/>prediction, weave shader,<br/>full-screen output"]
        cli["slens<br/>(CLI)"]
    end
    board <-->|SR+ commands| core
    cam -->|frames| track
    core -->|lens geometry + maps| render
    core -->|camera geometry| track
    track -->|eye position, cm| render
    render -->|woven frame| panel
    cli --- core & track & render
```

Four things are needed for a 3D picture, and the sections below follow them in order:
the lens has to be on (1–2); the exact geometry of the lens has to be known (3); each
subpixel has to show the view that the lens sends towards the right eye (4–5); and that
depends on where the eyes are, at the moment the frame is lit (6–9).

### 1. The lens

A lenticular display puts a sheet of tiny cylinder lenses in front of the panel. Each
lens is less than two pixels wide. Seen from a given direction, it magnifies a narrow
strip of the subpixels underneath it and hides the rest. Because your eyes are about
6.5 cm apart they look through each lens from slightly different directions, so they see
different subpixels: draw the left image on the subpixels the left eye sees and the right
image on the others, and each eye gets its own picture.

![Cross-section: subpixels, glass, lenticular lens, and rays to the two eyes](docs/img/lens-cross-section.svg)

On this monitor the lens is **switchable**: switched off it behaves like flat glass and
the panel is an ordinary 4K screen; switched on, the lenses form. Switching is all the
lens board does. There is no separate "3D mode" in the panel: the woven picture is just
a normal 3840×2160 frame that happens to make sense through the lens (shown on this unit:
with only the lens command sent, the test patterns appear in depth).

Two details make the weaving harder than the cartoon above:

- **The lens is slanted** by about 16.6°, so a lens edge crosses each pixel row a little
  further left than the row above. That spreads the loss of resolution over both
  directions instead of only the horizontal one, and avoids visible vertical stripes.
- **Its pitch is not a whole number of subpixels** (5.44 on this unit). Every subpixel
  sits at a different position inside its lens, so the left/right split has to be
  computed per subpixel, not per column. Red, green and blue of one pixel often go to
  different eyes.

![RGB subpixel grid with slanted lens edges and the half-cycle each subpixel falls in](docs/img/slanted-lens.svg)

### 2. The lens board and its protocol

The lens is driven by an "SR Lens Switch Board", USB `354b:0116`, a CDC-ACM serial device
(`/dev/cu.usbmodem*` on macOS).

- **Port:** 19200 8N1, RTS asserted, DTR de-asserted. Commands end in `\r`; replies end in
  `\r\nOK\r\n` or an `ERROR...` line.
- **Idle console:** `S` starts the `SR+` session. `U` is the bootloader and **must never be
  sent**; it may brick the board. `slens-core` has a closed set of commands and no way to
  send anything else.
- **Login:** a mutual challenge-response. Lens and calibration commands are refused until
  it succeeds, and it lasts until the board leaves the USB bus.

```mermaid
sequenceDiagram
    autonumber
    participant H as slens
    participant B as Lens board
    H->>B: S
    Note over B: leaves and rejoins USB<br/>in SR+ command mode
    H->>H: wait, reopen the port
    H->>B: SR+INFO
    B-->>H: versions, Authenticated: 0, Lens enabled: 0
    H->>B: SR+NONCE=(our nonce)
    H->>B: SR+AUTH
    B-->>H: board's proof over our nonce (form checked)
    H->>B: SR+NONCE
    B-->>H: board nonce
    H->>B: SR+AUTH=(our response)
    B-->>H: OK
    H->>B: SR+LENS=1
    B-->>H: OK (lens on, 3D)
```

If the board is replugged or the session goes stale, `slens` redoes both steps by
itself. `pattern` holds a guard that sends `SR+LENS=0` however it ends, and opens a fresh
session to do so if the old one has died.

### 3. Factory calibration

Every unit is measured at the factory, and the results are stored on the lens board.
`slens` reads them once at start-up (it takes a few seconds):

```mermaid
flowchart TB
    chip["SR+CHIP<br/>chip identity, 32 bytes"] --> pw["archive password<br/>(derived from it)"]
    cal3d["SR+CAL3D<br/>128 kB block"] --> zip["encrypted 7z archive"]
    pw --> zip
    zip --> eini["3dstack.eini<br/>(lightly obfuscated INI)"]
    zip --> mapA["3DStackCorrection_A.png<br/>phase map, 960×540"]
    zip --> mapB["3DStackCorrection_B.png<br/>angle map, 960×540"]
    eini --> lens["Lens: pitch, slant,<br/>gap d, index n, pixel size"]
    calcam["SR+CALCAM<br/>30 doubles"] --> camg["Camera: two views' intrinsics<br/>and distortion, view 1 → view 2"]
    calet["SR+CALET<br/>6 doubles"] --> scr["Camera → screen<br/>offset (cm) and angles (°)"]
```

| Value | This unit | Meaning |
|---|---|---|
| pitch | 5.442 subpixels | width of one lens, measured horizontally |
| slant | 0.2975 | horizontal shift of the lens per pixel of height |
| d | 0.2215 cm | distance from the subpixels to the lens |
| n | 1.52 | refractive index of the material between them |
| pixel size | 0.015525 cm | |
| phase map (A) | 960×540, 8-bit | per-area correction added to the phase, `a/255` cycles |
| angle map (B) | 960×540, 8-bit | per-area correction of the viewing-angle term |
| camera | ≈478 px focal length, 12.0 cm baseline | two 640×480 views side by side |

`--nominal` uses published numbers for a similar panel and flat maps instead; good enough
to see something, not to judge quality. `--calibration DIR` reads the files the vendor
software unpacks on Windows.

### 4. Weaving: the phase of every subpixel

The core of the weave is one number per subpixel, its **phase**: where, inside its lens,
the subpixel appears when seen from the viewer's position, in lens widths ("cycles").
Only the fractional part matters; one half of each cycle goes to one eye and the other
half to the other.

Seen straight on, the phase is just the subpixel's position measured across the slanted
lenses. For a pixel at `cx`, `cy` from the screen centre and colour channel `c`
(0 = red):

```
under_lens = (3 · (cx + slant · cy) + c) / pitch
```

(3 because there are three subpixels per pixel, and `pitch` is in subpixels.)

Seen from an angle, the eye looks through the glass at a slant, and so sees the subpixel
through a point of the lens that is shifted by `d · tan θ`, where θ is the angle inside the
glass after refraction:

![Refraction in the lens glass shifts where the eye sees a subpixel](docs/img/refraction.svg)

`weave.rs` computes that shift in closed form, with Snell's law and a correction for the
eye's distance being measured from the panel while the bending happens at the lens. In
pixel units, with the eye at `(dx, dy)` sideways from the subpixel and `ez` away:

```
q     = 1 − d / (ez · n)
u     = dx + slant · dy                       # sideways offset, along the slant
bend  = sqrt(1 + (dx² + dy²) · (n² − 1) · (q / (n · ez))²)
shift = 3 · d · q · u / (pitch · n · ez · bend)

phase = under_lens + shift − 2 · (u / ez) · (B − 0.5) + A
```

`A` and `B` are the two factory maps, sampled bilinearly at the pixel. A test in
`weave.rs` checks the formula against Snell's law solved numerically, and another checks
it against the GPU version in `weave.wgsl` pixel by pixel, because the shader is what
actually runs.

The phase is very sensitive to the eye position: **about 0.087 cycles per centimetre of
sideways head movement at 60 cm**. That is why the weave has to follow the eyes, and
follow them quickly.

### 5. From phase to colour

The fragment shader (`weave.wgsl`) runs once per pixel at 3840×2160 and handles R, G and B
separately, because each has its own phase:

1. **Phase**, as above, with the eye at the midpoint between the viewer's eyes.
2. **Which view.** Relative to `BETWEEN_EYES` (the phase seen from that midpoint), the
   two halves of each cycle belong to the two eyes. The change-over is a steep ramp,
   0.05 cycles wide, rather than a hard step, so that subpixels right on a lens boundary
   mix both views instead of flickering between them.
3. **Crosstalk.** Each eye still catches about 1.3% of the other view through the lens.
   The shader pre-compensates: it pushes the two views apart by that much (`l − c·(r − l)`
   and `r + c·(r − l)`), so after the leak each eye sees close to its own image.

![Share of the right view in a subpixel against its phase](docs/img/weave-function.svg)

With the eyes 6.5 cm apart at 60 cm, each eye sits about 0.28 cycles from the midpoint,
near the middle of its half. The margin to the nearest change-over is about 0.2 cycles,
roughly 2.3 cm of head movement: a stale or wrong eye position beyond that gives one eye
the other eye's image.

`BETWEEN_EYES` is −0.25. It was measured on this unit with the vernier pattern (−0.22),
then rounded; see [docs/hardware-notes.md](docs/hardware-notes.md).

The test patterns use the same path: `1` and `2` put a flat colour in each view, which is
the quickest check that each eye sees one colour; `3` is a checkerboard at screen depth
with a ring in front of it and a disc behind it; `4` shows only a thin slice of every
cycle, for photographing the phase through the lens; `5` is a vernier for measuring the
phase error at 15 places on the screen.

### 6. Finding the eyes

The monitor has a stereo camera above the screen: one USB device (`04f2:b7f4`) that sends
two 640×480 monochrome views side by side, 60 times a second. `slens-track` turns each
frame into the 3D position of the viewer's eyes, in centimetres from the screen centre.

```mermaid
flowchart TB
    f["frame: two 640×480 views"] --> q{"eyes known in<br/>the previous frame?"}
    q -- no --> whole["YuNet face model<br/>on the whole view"]
    whole --> crop
    q -- yes --> follow["follow: find the area around<br/>each eye again (patch correlation)"]
    follow --> crop["YuNet again on a 320×256 crop,<br/>face at a fixed size, twice,<br/>half a grid cell apart"]
    crop --> blend["detection pulls the followed<br/>position 30% of the way"]
    blend --> align["match each eye between the<br/>two views, both ways, sub-pixel"]
    align --> und["remove lens distortion<br/>(factory intrinsics)"]
    und --> tri["triangulate each eye:<br/>closest point of the two rays"]
    tri --> scr["camera → screen<br/>(factory offset and angles)"]
    scr --> chk{"believable?<br/>eyes 5–8 cm apart,<br/>rays miss < 8 mm,<br/>25–150 cm away"}
    chk -- yes --> out["eye midpoint + capture time"]
    chk -- no --> drop["dropped"]
```

The steps, and why each is there:

- **Face model.** [YuNet](https://github.com/ShiqiYu/libfacedetection) (MIT, 230 kB,
  included) finds the face and five landmarks, of which only the eye centres are used. It
  runs on the CPU through `tract`. The camera is monochrome, so the brightness goes into
  all three colour inputs.
- **Fixed-size crop.** The model's error depends on where the face lands on its internal
  grid. Running it again on a crop that puts the face at the same place and size every
  frame makes that error the same from frame to frame; running it twice, shifted by half a
  grid cell, and averaging cancels much of the rest. The crop is sized from the distance
  between the two views, not from the eye distance the model just reported, so the
  model's own error does not feed back into it.
- **Following.** Comparing image patches between frames (normalised cross-correlation, a
  coarse search on both eyes together, then hill-climbing with a parabola fit) gives the
  movement to a fraction of a pixel, but drifts slowly. Detection does not drift but
  jumps. Each frame takes 70% of the followed position and 30% of the detected one.
- **Stereo matching.** The distance to the viewer depends on the small difference in eye
  position between the two views (about 95 px at 60 cm), so a one-pixel error there is
  about 6 mm in depth. The same patch matching finds the eyes of one view in the
  other, in both directions, and takes the middle.
- **Triangulation.** Each eye pixel, with lens distortion removed (the inverse of
  OpenCV's 8-parameter model, by iteration), defines a ray from its camera. The eye is
  the point closest to both rays; how far the rays miss each other is a free quality
  check.
- **Screen coordinates.** The factory offset and angles turn camera millimetres into
  centimetres from the screen centre: right, up, and out towards the viewer.

Frames stay in memory and nothing is sent anywhere. `slens track --csv` prints every
measurement per frame; `--record` and `--replay` save and rerun raw camera clips, so that
changes to the tracker can be compared on the same input.

### 7. Predicting where the eyes will be

The camera timestamps each frame. By the time that frame has been processed, the weave
drawn and the panel has lit it, the head has moved on: with an earlier tracker the camera
frame was about 60 ms old when the weave was drawn, before the display's own delay. At 30
cm/s that is about 2 cm, or 0.16 cycles, a large part of the 0.2-cycle margin.

So the renderer does not use the latest position directly. `motion.rs` keeps the last four
positions with their capture times, fits a straight line through them (least squares),
and reads it at the moment the frame is expected to be **seen**: now plus a display delay
(30 ms by default, adjustable with `d`/`D`).

- A gap of more than 60 ms between samples starts a new line, so an old movement is not
  continued after tracking was lost.
- It never extrapolates more than 120 ms past the last sample. If tracking stops, the
  picture stays where it last was instead of drifting off.
- Four samples is the compromise measured on a recorded head movement: fewer is noisy,
  more lags. It cut the error of a 60 ms delay to about a fifth.

### 8. The display path on macOS

The weave only works if every pixel the shader writes lands on exactly one panel pixel,
unchanged. Several things in a normal desktop break that, and `slens-render` deals with
each:

| Problem | What `slens` does |
|---|---|
| macOS scales most modes (e.g. 2560×1440 "looks like" renders at 5120×2880) | Finds the Acer panel by its EDID, switches to a mode drawn at exactly 3840×2160 and flagged native, at the same refresh rate (usually "1920×1080" at 2×), and switches back when done |
| wgpu tags its Metal layer with a colour space, so macOS converts colours and mixes channels | Clears the layer's colour space after every reconfigure |
| HDR mode tone-maps everything | Refuses to start while HDR is on |
| A window leaves title and menu bars over the weave | Full screen on the panel; the frame is 3840×2160 |

That every drawn pixel reaches the panel unscaled, with no chroma subsampling, and in R,
G, B order, was checked by photographing the subpixels through a macro lens; see
[docs/hardware-notes.md](docs/hardware-notes.md).

Drawing runs on its own thread, once per display refresh; the window's event loop on the
main thread only handles keys and incoming eye positions.

### 9. One frame, end to end

```mermaid
sequenceDiagram
    participant C as Camera (60 Hz)
    participant T as Tracker thread
    participant E as Event loop
    participant R as Render thread
    participant P as Panel
    C->>T: frame + capture time
    T->>T: detect, follow, match,<br/>triangulate, check
    T->>E: eye position + capture time
    E->>E: add to the motion line
    Note over R: every refresh
    R->>R: eye = line read at<br/>now + display delay
    R->>R: weave.wgsl: phase → view<br/>→ crosstalk → colour, per subpixel
    R->>P: present 3840×2160
    Note over P: lit one refresh later,<br/>seen through the lens
```

## Measured results

From one PSV27-2 on an Apple M2 Ultra; details and method in
[docs/hardware-notes.md](docs/hardware-notes.md).

- **Weave error** (vernier, 30 clicks, no manual adjustment): mean +0.021 cycles, 95% of
  clicks within 0.075. Clicking accuracy is included, so the weave itself is at least this
  good. With that, each eye saw one solid colour on the red/blue pattern, also while
  leaning between 67 and 50 cm, and the depth scene showed in depth.
- **Frame pacing:** ten minutes at 60 Hz, 36806 frames for about 36805 refreshes.
- **Delay** from camera timestamp to drawing: median 62 ms, 95% within 75 ms (measured
  with an earlier, temporary tracker).
- **Exits:** the lens was off afterwards after Escape, Cmd+Q and SIGTERM.

Open: whether the eye distance is about 1 cm short (both runs suggest it), how quickly the
picture recovers after sideways movement, and modes above 60 Hz.

## Development

```sh
cargo test --workspace          # no hardware needed
cargo clippy --workspace --all-targets -- -D warnings
```

| Crate | Contents |
|---|---|
| `slens-core` | discovery, serial protocol, login, factory calibration |
| `slens-track` | camera (AVFoundation), YuNet, patch matching, triangulation, clips |
| `slens-render` | weave formula and shader, motion prediction, full-screen output (macOS) |
| `slens-cli` | the `slens` binary |

Some tests use real data from the git-ignored `local/` folder and are skipped unless you
pass `-- --ignored`:

- Login: `local/auth-vectors.txt`, as hex: `chip <16 bytes>`, `sechip <16 bytes>`, then
  `vector <64-byte board nonce> <32-byte response>` lines.
- Calibration: the board's blocks in `local/probes/cal`.

The diagrams in `docs/img` are generated from the same formulas as the code:
`python3 -I docs/img/diagrams.py docs/img`.

## Interoperability

The lens and its calibration only answer after a login, and the calibration archive is
encrypted. `slens` includes the login and the archive key so that owners can use the
monitor they bought with other operating systems and software. They are published for
that purpose, under 17 U.S.C. §1201(f) and Article 6 of the EU Software Directive
(2009/24/EC). Both were already public under MIT in macdissey-3d. `slens` contains no
vendor binaries, firmware or assets; the calibration it reads stays on the user's machine.

## Credits

- The login response, the calibration block layouts and archive handling, and the
  camera-to-screen transform are ported from
  [Fulviuus/macdissey-3d](https://github.com/Fulviuus/macdissey-3d) (MIT); the licence
  notice is in `crates/slens-core/src/auth.rs`. Its `WeaverMath.cpp` agrees with the phase
  formula here.
- The use of the correction maps and the crosstalk filter follow
  [m-j-tilley/just-weave](https://github.com/m-j-tilley/just-weave) (MIT).
- Face detection: [YuNet](https://github.com/ShiqiYu/libfacedetection) by Shiqi Yu (MIT),
  licence in `crates/slens-track/models/LICENSE.yunet`.
- The rest is written from USB captures and measurements of the author's own monitor.
