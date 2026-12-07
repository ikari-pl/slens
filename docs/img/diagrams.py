"""Generate the README's optics diagrams as SVG. Usage: python3 -I docs/img/diagrams.py docs/img"""
import math
import sys
from pathlib import Path

OUT = Path(sys.argv[1])
OUT.mkdir(parents=True, exist_ok=True)

INK = "#1f2430"
MUTED = "#6b7280"
LEFT = "#e8892b"   # left view
RIGHT = "#2f7ed8"  # right view
GLASS = "#dbe9f6"
FONT = 'font-family="Helvetica, Arial, sans-serif"'


def svg(w, h, body, title):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" '
        f'role="img" aria-label="{title}">\n<title>{title}</title>\n'
        f'<rect width="{w}" height="{h}" fill="#ffffff"/>\n{body}\n</svg>\n'
    )


def text(x, y, s, size=13, fill=INK, anchor="start", weight="normal", italic=False):
    style = ' font-style="italic"' if italic else ""
    return (f'<text x="{x:.1f}" y="{y:.1f}" {FONT} font-size="{size}" fill="{fill}" '
            f'text-anchor="{anchor}" font-weight="{weight}"{style}>{s}</text>')


def line(x1, y1, x2, y2, stroke=INK, width=1.0, dash=None, opacity=1.0, marker=None):
    d = f' stroke-dasharray="{dash}"' if dash else ""
    m = f' marker-end="url(#{marker})"' if marker else ""
    return (f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="{stroke}" '
            f'stroke-width="{width}" opacity="{opacity}"{d}{m}/>')


ARROWS = f"""<defs>
<marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{INK}"/></marker>
<marker id="arrowL" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{LEFT}"/></marker>
<marker id="arrowR" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="{RIGHT}"/></marker>
</defs>"""


def eye(x, y, label, colour):
    return (f'<ellipse cx="{x}" cy="{y}" rx="22" ry="12" fill="#fff" stroke="{INK}" stroke-width="1.5"/>'
            f'<circle cx="{x}" cy="{y}" r="7" fill="{colour}"/>'
            + text(x, y - 20, label, 13, colour, "middle", "bold"))


# 1. Cross-section: how a lenticular lens sends alternate columns to each eye.
def cross_section():
    w, h = 880, 430
    panel_y, lens_y = 340, 255
    sub, per = 22, 4              # schematic: 4 subpixels per lenslet
    n_lens = 7
    x0 = 120
    le, re = (330, 60), (490, 60)
    b = [ARROWS]
    # glass
    b.append(f'<rect x="{x0}" y="{lens_y}" width="{n_lens*per*sub}" height="{panel_y-lens_y}" fill="{GLASS}"/>')
    for i in range(n_lens):
        lx = x0 + i * per * sub
        cx = lx + per * sub / 2
        # subpixels: right half of the lenslet is seen from the left, and vice versa
        for k in range(per):
            colour = RIGHT if k < per // 2 else LEFT
            b.append(f'<rect x="{lx+k*sub+1:.1f}" y="{panel_y}" width="{sub-2}" height="26" fill="{colour}"/>')
        b.append(f'<path d="M{lx:.1f},{lens_y} Q{cx:.1f},{lens_y-42} {lx+per*sub:.1f},{lens_y}" '
                 f'fill="{GLASS}" stroke="{INK}" stroke-width="1.3"/>')
        top = (cx, lens_y - 21)
        # light paths: subpixel -> lens apex -> eye (straight lines, schematic)
        sl = (lx + 3 * sub, panel_y)   # a left-view subpixel
        sr = (lx + 1 * sub, panel_y)   # a right-view subpixel
        b.append(line(*sl, *top, LEFT, 1, opacity=0.8))
        b.append(line(*sr, *top, RIGHT, 1, opacity=0.8))
        b.append(line(*top, le[0], le[1] + 14, LEFT, 1, opacity=0.55))
        b.append(line(*top, re[0], re[1] + 14, RIGHT, 1, opacity=0.55))
    b.append(eye(*le, "left eye", LEFT))
    b.append(eye(*re, "right eye", RIGHT))
    right_edge = x0 + n_lens * per * sub
    b.append(text(right_edge + 12, lens_y - 14, "lenticular lens", 13))
    b.append(text(right_edge + 12, lens_y + 2, "(cylinder lenses,", 12, MUTED))
    b.append(text(right_edge + 12, lens_y + 17, "switchable)", 12, MUTED))
    b.append(text(right_edge + 12, (lens_y + panel_y) / 2 + 22, "glass, d ≈ 2.2 mm", 12, MUTED))
    b.append(text(right_edge + 12, (lens_y + panel_y) / 2 + 37, "index n ≈ 1.52", 12, MUTED))
    b.append(text(right_edge + 12, panel_y + 18, "subpixels", 13))
    b.append(text(x0, panel_y + 50, "orange: left view", 13, LEFT, weight="bold"))
    b.append(text(x0 + 140, panel_y + 50, "blue: right view", 13, RIGHT, weight="bold"))
    b.append(text(x0, panel_y + 70,
                  "Schematic: the real lens is about 5.44 subpixels wide and slanted, so the split is not whole columns.",
                  12, MUTED, italic=True))
    return svg(w, h, "\n".join(b), "Cross-section of a lenticular lens sending alternate subpixels to each eye")


# 2. Slanted lens over the RGB subpixel grid, computed from the shader's lens coordinate.
def slanted_grid():
    pitch, slant = 5.442, 0.2975       # this unit's factory numbers
    cols, rows = 14, 9
    sw, sh = 14, 42                    # one subpixel; a pixel is 3 * sw by sh
    ox, oy = 40, 60
    w, h = ox * 2 + cols * 3 * sw + 210, oy + rows * sh + 70
    chan = ["#e5484d", "#30a46c", "#3e63dd"]
    b = [text(ox, 32, "Panel subpixels under the slanted lens (lens straight ahead, flat correction maps)", 14, INK, weight="bold")]
    for r in range(rows):
        for c in range(cols):
            for ch in range(3):
                # under_lens from weave.rs: (3 (x + slant y) + channel) / pitch, in cycles
                ph = (3 * (c + slant * r) + ch) / pitch
                f = ph - math.floor(ph)
                view = LEFT if f < 0.5 else RIGHT
                x = ox + (3 * c + ch) * sw
                y = oy + r * sh
                b.append(f'<rect x="{x}" y="{y}" width="{sw}" height="{sh}" fill="{view}" opacity="0.30"/>')
                b.append(f'<rect x="{x+3}" y="{y+5}" width="{sw-6}" height="{sh-10}" rx="2" fill="{chan[ch]}"/>')
    # lens boundaries: where (3 (x + slant y)) / pitch is a whole number; y grows downwards
    gw, gh = cols * 3 * sw, rows * sh
    b.append(f'<clipPath id="grid"><rect x="{ox}" y="{oy}" width="{gw}" height="{gh}"/></clipPath>')
    lines = []
    for k in range(-3, 12):
        # subpixel coordinate s = 3x; boundary s + 3 slant y = k pitch  ->  s = k pitch - 3 slant y
        x_top = ox + k * pitch * sw
        x_bot = ox + (k * pitch - 3 * slant * rows) * sw
        lines.append(line(x_top, oy, x_bot, oy + gh, INK, 1.6))
    b.append(f'<g clip-path="url(#grid)">{"".join(lines)}</g>')
    b.append(f'<rect x="{ox}" y="{oy}" width="{gw}" height="{gh}" fill="none" stroke="{INK}"/>')
    lx = ox + gw + 24
    b.append(text(lx, oy + 14, "black lines: lens edges", 13))
    b.append(text(lx, oy + 34, f"pitch {pitch} subpixels", 12, MUTED))
    b.append(text(lx, oy + 50, f"slant {slant} px per px", 12, MUTED))
    b.append(text(lx, oy + 66, f"(≈ {math.degrees(math.atan(slant)):.1f}° from vertical)", 12, MUTED))
    b.append(f'<rect x="{lx}" y="{oy+92}" width="16" height="16" fill="{LEFT}" opacity="0.45"/>')
    b.append(text(lx + 24, oy + 105, "first half of a cycle", 12))
    b.append(f'<rect x="{lx}" y="{oy+116}" width="16" height="16" fill="{RIGHT}" opacity="0.45"/>')
    b.append(text(lx + 24, oy + 129, "second half", 12))
    b.append(text(lx, oy + 164, "Every subpixel gets a", 12, MUTED))
    b.append(text(lx, oy + 180, "phase: where it sits in", 12, MUTED))
    b.append(text(lx, oy + 196, "its lens, 0 to 1 cycle.", 12, MUTED))
    b.append(text(lx, oy + 220, "Because of the slant, R, G", 12, MUTED))
    b.append(text(lx, oy + 236, "and B of one pixel often", 12, MUTED))
    b.append(text(lx, oy + 252, "go to different eyes.", 12, MUTED))
    b.append(text(ox, oy + gh + 30, "Background tint: which half of the lens cycle each subpixel falls in. Computed with this unit's numbers.", 12, MUTED, italic=True))
    return svg(w, h, "\n".join(b), "RGB subpixel grid under a slanted lenticular lens")


# 3. Refraction: why the eye position moves the phase.
def refraction():
    w, h = 760, 400
    panel_y, lens_y = 330, 230
    s = (228, panel_y)
    hit = (300, lens_y)
    eye_pt = (640, 50)
    b = [ARROWS]
    b.append(f'<rect x="60" y="{lens_y}" width="640" height="{panel_y-lens_y}" fill="{GLASS}"/>')
    b.append(line(60, lens_y, 700, lens_y, INK, 1.4))
    b.append(line(60, panel_y, 700, panel_y, INK, 2.5))
    b.append(text(70, panel_y + 22, "panel (subpixels)", 13))
    b.append(text(70, lens_y - 10, "lens surface", 13))
    b.append(f'<circle cx="{s[0]}" cy="{s[1]}" r="5" fill="{LEFT}"/>')
    b.append(text(s[0], s[1] + 24, "subpixel", 13, LEFT, "middle", "bold"))
    b.append(line(*s, *hit, LEFT, 2.2))
    b.append(line(*hit, *eye_pt, LEFT, 2.2, marker="arrowL"))
    b.append(eye(*eye_pt, "eye", LEFT))
    # normals and angles
    b.append(line(hit[0], lens_y - 120, hit[0], panel_y, MUTED, 1, dash="4 4"))
    b.append(line(s[0], lens_y, s[0], panel_y, MUTED, 1, dash="4 4"))
    b.append(text(hit[0] + 8, lens_y + 46, "θ", 15, INK, italic=True))
    b.append(text(hit[0] + 26, lens_y - 64, "φ", 15, INK, italic=True))
    b.append(text(hit[0] + 56, lens_y - 96, "sin φ = n · sin θ  (Snell)", 13, INK))
    # shift and d
    b.append(line(s[0], lens_y + 16, hit[0], lens_y + 16, INK, 1.2, marker="arrow"))
    b.append(text((s[0] + hit[0]) / 2, lens_y + 32, "d · tan θ", 13, INK, "middle"))
    b.append(line(110, lens_y, 110, panel_y, INK, 1.2, marker="arrow"))
    b.append(text(118, (lens_y + panel_y) / 2 + 5, "d (glass, index n)", 13))
    b.append(text(60, 30, "The eye sees the subpixel through the lens at its own position plus d · tan θ.", 13, INK, weight="bold"))
    b.append(text(60, 50, "That point, measured along the slant in lens widths, is the phase.", 13, INK))
    b.append(text(60, 70, "Move the eye and θ changes, so the phase changes: ~0.087 cycles per cm at 60 cm.", 13, MUTED))
    return svg(w, h, "\n".join(b), "Refraction through the lens glass shifts where a subpixel appears")


# 4. The weave: how much of each view a subpixel shows, by its phase.
def weave_curve():
    w, h = 820, 360
    ox, oy, pw, ph_ = 80, 60, 640, 200
    slope, between = 10.0, -0.25
    eps = 0.0128535
    b = [ARROWS]

    def X(p):  # p = phase - BETWEEN_EYES, from -0.25 to 1.25
        return ox + (p + 0.25) / 1.5 * pw

    def Y(v):
        return oy + ph_ - v * ph_

    # zones
    for a, c, col in [(0.025, 0.475, LEFT), (0.525, 0.975, RIGHT), (-0.475, -0.025, RIGHT), (1.025, 1.475, LEFT)]:
        a2, c2 = max(a, -0.25), min(c, 1.25)
        if a2 < c2:
            b.append(f'<rect x="{X(a2):.1f}" y="{oy}" width="{X(c2)-X(a2):.1f}" height="{ph_}" fill="{col}" opacity="0.12"/>')
    pts = []
    for i in range(601):
        p = -0.25 + 1.5 * i / 600
        ph = p + between
        f = (ph - between - 0.25) % 1.0
        t = abs(2 * f - 1)
        wgt = min(1.0, max(0.0, -t * slope + slope * 0.5 + 0.5))
        pts.append(f"{X(p):.1f},{Y(wgt):.1f}")
    b.append(f'<polyline points="{" ".join(pts)}" fill="none" stroke="{INK}" stroke-width="2.2"/>')
    b.append(line(ox, oy + ph_, ox + pw, oy + ph_, INK, 1))
    b.append(line(ox, oy, ox, oy + ph_, INK, 1))
    for p in [0, 0.25, 0.5, 0.75, 1.0]:
        b.append(line(X(p), oy + ph_, X(p), oy + ph_ + 5, INK))
        b.append(text(X(p), oy + ph_ + 20, f"{p:g}", 12, INK, "middle"))
    b.append(text(ox + pw / 2, oy + ph_ + 42, "phase − BETWEEN_EYES (cycles)", 13, INK, "middle"))
    b.append(text(ox - 10, Y(1) + 4, "right", 12, RIGHT, "end", "bold"))
    b.append(text(ox - 10, Y(0) + 4, "left", 12, LEFT, "end", "bold"))
    b.append(text(ox, 30, "Share of the right view in a subpixel (weave.wgsl, FILTER_SLOPE = 10)", 14, INK, weight="bold"))
    # eyes: ±0.28 cycles from the midpoint at 6.5 cm apart, 60 cm away
    sep = 3.25 * 0.087
    for p, col, lab in [(sep, LEFT, "an eye ≈ +0.28"), (1 - sep, RIGHT, "other eye ≈ −0.28")]:
        b.append(line(X(p), oy - 4, X(p), oy + ph_, col, 1.5, dash="5 4"))
        b.append(text(X(p), oy - 8, lab, 12, col, "middle", "bold"))
    b.append(text(ox, oy + ph_ + 66, "Changeovers are 0.05 cycles wide, at 0 and 0.5. Eyes 6.5 cm apart at 60 cm sit about 0.28 cycles either side", 12, MUTED, italic=True))
    b.append(text(ox, oy + ph_ + 84, "of the midpoint: ~0.2 cycles, or ~2.3 cm of head movement, from the nearest changeover.", 12, MUTED, italic=True))
    return svg(w, h + 30, "\n".join(b), "Weave function: right-view share against phase")


for name, fn in [("lens-cross-section", cross_section), ("slanted-lens", slanted_grid),
                 ("refraction", refraction), ("weave-function", weave_curve)]:
    (OUT / f"{name}.svg").write_text(fn())
    print("wrote", name)
