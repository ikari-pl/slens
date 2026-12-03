# Hardware notes: PSV27-2 on macOS

Measured on one Acer PSV27-2 connected to an Apple M2 Ultra, 2026-12-03.
Each item says how it was established.

## Lens board

- USB `354b:0116`, hardware 16, firmware 3.16.49.
- Unplugging USB loses the login (`Authenticated: 0`) and the session. `slens`
  restarts both unaided; tested with a USB replug. A monitor power-cycle has not
  been tested separately.

## Tracking camera

- USB `04f2:b7f4`, a UVC camera. Formats reported by AVFoundation:

  | Size | Pixel format | Rate |
  |---|---|---|
  | 640x480 | yuvs | 30 |
  | 640x480 | 420v | 60 |
  | 1280x480 | 420v | 60 |
  | 1280x480 | yuvs | 15 |

- **1280x480 is a side-by-side stereo pair**, two 640x480 views (seen in a
  captured frame). The image is monochrome: chroma is exactly 128 with zero
  deviation.
- Rate: about 1.2 s of irregular start-up, then steady 16-17 ms intervals (60 fps)
  in a room lit at night.
- AVFoundation reports locked and continuous-auto exposure as supported.
- Not established: whether the sensor is infrared, and whether an illuminator
  exists or needs switching on. Test in a dark room.

## Calibration reads

`SR+CALCAM`, `SR+CALET` and `SR+CAL3D` are reads: the vendor software sends each once,
without arguments, at start-up in two USB captures of this unit. They need a login.
Replies are `\r\n<payload>\r\nOK\r\n`.

| Command | Payload | Contents |
|---|---|---|
| `SR+CALCAM` | 256 bytes | header 248, version 1, then doubles; parses as stereo intrinsics, distortion, rotation, translation |
| `SR+CALET` | 256 bytes | header 56, version 1; camera-to-display translation (cm) and rotation (degrees) |
| `SR+CAL3D` | 131072 bytes | length word, then an encrypted 7z archive of about 96 kB |
| `SR+CHIP` | 32 bytes | printable chip identity; the archive password derives from it |

Sizes and headers are the same as those macdissey-3d documents for the Samsung G90XF.

The archive opens the same way as the Samsung's and holds `3dstack.eini` and two
correction maps. On this unit: pitch 5.442 subpixels, slant 0.2975, spacing 0.2215 cm,
index 1.52, pixel size 0.015525 cm, layout LRGB, no `phc`. The maps are **960x540**
8-bit greyscale, not 480x270 as on the Samsung.

Plausibility: focal length about 478 px, stereo baseline 12.0 cm. Triangulating a
seated viewer's eyes by hand from one frame gives about 82 cm. The left half of the
frame is view 1 of the calibration and the right half view 2.

## Display

- macOS offers modes with a 3840x2160 pixel backing, flagged native, at 24, 30, 60,
  120, 144 and 160 Hz, both as 1920x1080 points at 2x and as 3840x2160 at 1x.
- The mode in use during the probe was 2560x1440 at 2x (5120x2880, scaled): unusable
  for weaving.
- Recipe: list modes with `CGDisplayCopyAllDisplayModes` and
  `kCGDisplayShowDuplicateLowResolutionModes`, and choose one whose `pixelWidth` x
  `pixelHeight` is 3840x2160 with the native flag (`0x02000000`).
- Extended dynamic range is 1.0 (HDR off).
- EDID vendor `0x0472` (ACR), model `0x0003`.

- The video path is DisplayPort from the Mac, converted to HDMI before the panel
  (`Transport` in ioreg). The pixel proof below shows that chroma is not subsampled.
- **wgpu 30 always sets a colour space on its Metal layer** (`wgpu-hal`
  `src/metal/surface.rs`), so macOS converts colours and mixes the channels. The
  presenter has to clear it after every `configure`:
  `surface.as_hal::<Metal>()`, then `render_layer().lock().setColorspace(None)`.
  Found by reading the source. The pixel proof ran with the colour space cleared; what
  the panel shows without that was not tested.

## Pixel proof: passed

A full-screen wgpu window (3840x2160, `Bgra8Unorm`, colour space cleared) in the
1920x1080 at 2x, 60 Hz mode, lens off, photographed with a phone macro lens. Subpixels
are resolved. Stripe periods were measured by FFT in strips next to each other in the
same photo, so scale and tilt cancel:

| Measured | Ratio | Expected |
|---|---|---|
| one-pixel red/blue columns : the panel's own pixel grid (solid green) | 2.000 | 2 |
| one-pixel R,G,B columns : one-pixel black/white columns | 1.500 | 1.5 |

- Each drawn pixel lands on one panel pixel; there is no scaling.
- Chroma is not subsampled: adjacent red and blue pixels stay separate, with unlit
  subpixels between them.
- Subpixel order is consistent with R, G, B from left to right. In the R,G,B columns
  the blue and the next red are neighbours, and green stands alone between dark gaps.
- The unlit gaps read 0 in the photo in all channels. The phone's processing raises
  contrast, so this rules out gross mixing of channels, not small leakage.

## Weave error, first measurement

`slens pattern`, pattern 5 (vernier): 15 places per eye, one click each, one seated viewer
at about 63 cm, eye position from the tracking camera (Apple Vision, factory calibration).

- With the first version of the weave the error was -0.221 cycles on average (standard
  error 0.008), with the same sign at all 30 places. The changeover point of the weave was
  moved by 0.25 cycles as a result, which leaves about +0.03.
- The places differ from that average by 0.042 cycles (standard deviation). Clicking
  accuracy is included and not known separately, so this is an upper bound on the weave
  error, not a measurement of it. The target of 0.02 cycles (95%) is not shown to be met.
- A distance error of -1.2 cm or a pitch error of +0.0002 would explain part of the
  spread (3 to 4 standard errors, one session). Neither was applied.
- The correction maps vary by about 0.01 cycles, below what this session can resolve, so
  it does not show that they are applied the right way round.
- Second run, after that change, no manual adjustment, viewer at about 66 cm: mean error
  +0.021 cycles (left eye +0.004, right eye +0.038), 95% of clicks within 0.075, worst
  0.093. The pattern over the screen repeats only partly between runs (correlation 0.3 to
  0.6); the part that does not repeat is 0.02 to 0.03 per click, so most of the spread is
  clicking. The 0.02 target is still not shown to be met, nor shown to be missed by much.
- What the viewer saw in that run, with no adjustment: each eye one solid colour on the
  red/blue pattern, also while leaning between 67 and 50 cm; on the depth scene the ring in
  front of the screen and the disc behind it. So the panel needs no 3D command besides the
  lens.
- Both runs together put the eyes about 1 cm farther away than measured (0.95 +- 0.20).
  The viewer also preferred +1 cm when adjusting by hand. Not corrected yet: it could be
  the temporary tracker. Check again with the M3 tracker.
- Map A: leaving it out fits slightly better (1.8 standard errors). Undecided; it is
  applied as in the references.
- Delay from camera timestamp to drawing: median 62 ms, 95% within 75 ms. Smoothing and
  the display come on top.

## Frame pacing and exits

- Ten minutes of a still pattern at 60 Hz, fixed eye position: 36806 frames in 613.4 s for
  about 36805 refreshes. The refresh count is estimated from the mode's nominal rate.
- Seven shorter runs with live tracking, 452 s together: 4 frames short, nearly all in one
  run. The very first run (184 s, fixed eye) was 67 short; the cause was not found and it
  has not come back. Check again with video in M4.
- The lens was off afterwards when ending with Escape, Cmd+Q and SIGTERM, and the display
  mode was back after the runs where it was checked (first run and SIGTERM). Ending by a
  stuck or crashed render thread, unplugging, or logging out was not tried on the panel.
- Recovery after sideways movement: not measured. The stopwatch on pattern 1 has a floor of
  about 100 ms, and most clicks landed on it.

## Still open

- Whether the link is full range (black and white levels). The phone's processing
  clips them, so the photos cannot tell.
- Frame pacing and modes above 60 Hz.
