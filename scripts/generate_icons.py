"""Generador determinista de íconos minimalistas multi-DPI para DualZoom (solo stdlib)."""

from pathlib import Path
import math
import struct
import zlib


def clamp(v: float, lo: float, hi: float) -> float:
    return lo if v < lo else (hi if v > hi else v)


def sd_segment(px: float, py: float, ax: float, ay: float, bx: float, by: float) -> float:
    pax, pay = px - ax, py - ay
    bax, bay = bx - ax, by - ay
    denom = bax * bax + bay * bay
    h = clamp((pax * bax + pay * bay) / denom, 0.0, 1.0) if denom > 1e-9 else 0.0
    dx = pax - bax * h
    dy = pay - bay * h
    return math.hypot(dx, dy)


def sd_rounded_box(px: float, py: float, hx: float, hy: float, r: float) -> float:
    qx = abs(px) - hx + r
    qy = abs(py) - hy + r
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    inside = min(max(qx, qy), 0.0)
    return outside + inside - r


def sd_rounded_box_at(
    px: float, py: float, cx: float, cy: float, hx: float, hy: float, r: float
) -> float:
    return sd_rounded_box(px - cx, py - cy, hx, hy, r)


def coverage(dist: float, aa: float) -> float:
    return clamp(0.5 - dist / aa, 0.0, 1.0)


def blend(
    dst: tuple[float, float, float, float], src: tuple[float, float, float, float]
) -> tuple[float, float, float, float]:
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (r, g, b, out_a)


def arrows_sdf(nx: float, ny: float, stroke: float, app_tile: bool) -> float:
    """Dos flechas diagonales opuestas (pinch-to-zoom) en [-1, 1]^2 (equivalente a viewBox 32x32)."""
    if app_tile:
        # Equivalente SVG: (18,7)->(25,7)->(25,14), asta (25,7)->(20.5,11.5) y simétrica
        tip = 0.5625     # 25 en [0..32]
        wing = 0.125     # 18 en [0..32]
        shaft = 0.28125  # 20.5 en [0..32]
    else:
        # Equivalente SVG: (19,4)->(28,4)->(28,13), asta (28,4)->(22,10) y simétrica
        tip = 0.75       # 28 en [0..32]
        wing = 0.1875    # 19 en [0..32]
        shaft = 0.375    # 22 en [0..32]

    # Flecha superior derecha (↗)
    d = sd_segment(nx, ny, wing, -tip, tip, -tip) - stroke
    d = min(d, sd_segment(nx, ny, tip, -tip, tip, -wing) - stroke)
    d = min(d, sd_segment(nx, ny, tip, -tip, shaft, -shaft) - stroke)

    # Flecha inferior izquierda (↙)
    d = min(d, sd_segment(nx, ny, -wing, tip, -tip, tip) - stroke)
    d = min(d, sd_segment(nx, ny, -tip, tip, -tip, wing) - stroke)
    d = min(d, sd_segment(nx, ny, -tip, tip, -shaft, shaft) - stroke)
    return d


def wheel_sdf(nx: float, ny: float, app_tile: bool) -> float:
    """Cápsula vertical central que representa la rueda del ratón."""
    if app_tile:
        # Equivalente SVG: rect x=14.5 y=12.5 w=3 h=7 rx=1.5
        return sd_rounded_box(nx, ny, 0.09375, 0.21875, 0.09375)
    # Equivalente SVG: rect x=14 y=12 w=4 h=8 rx=2
    return sd_rounded_box(nx, ny, 0.125, 0.25, 0.125)


def pause_bars_sdf(nx: float, ny: float) -> float:
    """Indicador geométrico de pausa (||) en la esquina inferior derecha."""
    # Equivalente SVG: rects (20,20,4,10,rx=1) y (26,20,4,10,rx=1)
    b1 = sd_rounded_box_at(nx, ny, 0.375, 0.5625, 0.125, 0.3125, 0.0625)
    b2 = sd_rounded_box_at(nx, ny, 0.75, 0.5625, 0.125, 0.3125, 0.0625)
    return min(b1, b2)


def render_rgba(size: int, fg: tuple[float, float, float], paused: bool, app_tile: bool) -> bytes:
    out = bytearray(size * size * 4)
    samples = 4 if size <= 64 else 2
    inv_s = 1.0 / samples
    aa = 2.0 / size

    # Radios de trazo exactos respecto a la cuadrícula 32x32 (stroke-width 2.6 en app, 3.0 en tray)
    if app_tile:
        stroke = 0.08125 if size >= 24 else 0.0875
    else:
        stroke = 0.09375

    tile_bg = (24.0 / 255.0, 24.0 / 255.0, 27.0 / 255.0)       # #18181B
    tile_border = (63.0 / 255.0, 63.0 / 255.0, 70.0 / 255.0)   # #3F3F46
    wheel_accent = (56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0)  # #38BDF8

    for y in range(size):
        for x in range(size):
            ar = ag = ab = aa_sum = 0.0
            for sy in range(samples):
                for sx in range(samples):
                    u = (x + (sx + 0.5) * inv_s) / size
                    v = (y + (sy + 0.5) * inv_s) / size
                    nx = u * 2.0 - 1.0
                    ny = v * 2.0 - 1.0

                    col = (0.0, 0.0, 0.0, 0.0)
                    if app_tile:
                        # Contenedor: rect x=1 y=1 w=30 h=30 rx=7 stroke-width=1
                        d_box = sd_rounded_box(nx, ny, 0.9375, 0.9375, 0.4375)
                        c_box = coverage(d_box, aa)
                        if c_box > 0.0:
                            col = blend(col, (*tile_bg, c_box))
                        d_rim = abs(d_box) - 0.03125
                        c_rim = coverage(d_rim, aa)
                        if c_rim > 0.0:
                            col = blend(col, (*tile_border, c_rim))

                        c_arrows = coverage(arrows_sdf(nx, ny, stroke, True), aa)
                        if c_arrows > 0.0:
                            col = blend(col, (*fg, c_arrows))

                        c_wheel = coverage(wheel_sdf(nx, ny, True), aa)
                        if c_wheel > 0.0:
                            col = blend(col, (*wheel_accent, c_wheel))
                    else:
                        d_sym = min(
                            arrows_sdf(nx, ny, stroke, False),
                            wheel_sdf(nx, ny, False),
                        )
                        c_sym = coverage(d_sym, aa)
                        if c_sym > 0.0:
                            sym_alpha = c_sym * (0.42 if paused else 1.0)
                            col = blend(col, (*fg, sym_alpha))

                        if paused:
                            c_pause = coverage(pause_bars_sdf(nx, ny), aa)
                            if c_pause > 0.0:
                                col = blend(col, (*fg, c_pause))

                    # Acumular premultiplicado para downsampling limpio
                    ar += col[0] * col[3]
                    ag += col[1] * col[3]
                    ab += col[2] * col[3]
                    aa_sum += col[3]

            n = samples * samples
            a_avg = aa_sum / n
            idx = (y * size + x) * 4
            if a_avg > 1e-6:
                out[idx] = int(clamp((ar / aa_sum) * 255.0 + 0.5, 0.0, 255.0))
                out[idx + 1] = int(clamp((ag / aa_sum) * 255.0 + 0.5, 0.0, 255.0))
                out[idx + 2] = int(clamp((ab / aa_sum) * 255.0 + 0.5, 0.0, 255.0))
                out[idx + 3] = int(clamp(a_avg * 255.0 + 0.5, 0.0, 255.0))
            else:
                out[idx : idx + 4] = b"\x00\x00\x00\x00"
    return bytes(out)


def encode_png(size: int, rgba: bytes) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw_rows = bytearray()
    stride = size * 4
    for y in range(size):
        raw_rows.append(0)  # Filter type 0 (None)
        raw_rows.extend(rgba[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw_rows), level=9)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def write_ico(path: Path, frames: list[tuple[int, bytes]]) -> None:
    count = len(frames)
    header = struct.pack("<HHH", 0, 1, count)
    entries = bytearray()
    payload = bytearray()
    offset = 6 + 16 * count

    for size, png_data in frames:
        w_byte = 0 if size >= 256 else size
        h_byte = 0 if size >= 256 else size
        entries.extend(
            struct.pack("<BBBBHHII", w_byte, h_byte, 0, 0, 1, 32, len(png_data), offset)
        )
        payload.extend(png_data)
        offset += len(png_data)

    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(header + bytes(entries) + bytes(payload))


def main() -> None:
    out_dir = Path(__file__).resolve().parent.parent / "assets" / "icons"
    tray_sizes = [16, 20, 24, 32, 40, 48, 64]
    app_sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]

    white = (1.0, 1.0, 1.0)
    charcoal = (24.0 / 255.0, 24.0 / 255.0, 27.0 / 255.0)  # #18181B

    specs = [
        ("app.ico", app_sizes, white, False, True),
        ("tray_light.ico", tray_sizes, white, False, False),
        ("tray_dark.ico", tray_sizes, charcoal, False, False),
        ("tray_light_paused.ico", tray_sizes, white, True, False),
        ("tray_dark_paused.ico", tray_sizes, charcoal, True, False),
    ]

    for filename, sizes, fg, paused, app_tile in specs:
        frames = [(s, encode_png(s, render_rgba(s, fg, paused, app_tile))) for s in sizes]
        target = out_dir / filename
        write_ico(target, frames)
        print(f"Generated {target.name}: {target.stat().st_size} bytes ({sizes})")


if __name__ == "__main__":
    main()
