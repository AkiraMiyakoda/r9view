# Copyright © 2027 Akira Miyakoda
#
# This software is released under the MIT License.
# https://opensource.org/licenses/MIT

"""Generate small decoder fixtures independently of r9view (Pillow and FFmpeg)."""
from pathlib import Path
from struct import pack, unpack_from
from subprocess import run

from PIL import Image

OUT = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / "decode"
SIZE = (48, 32)
COLORS = ("#ff0000", "#00ff00", "#0000ff", "#ffff00", "#ffffff", "#000000")


def chart(frame=0, alpha=False):
    image = Image.new("RGBA" if alpha else "RGB", SIZE)
    for i in range(6):
        x, y = i % 3 * 16, i // 3 * 16
        color = COLORS[(i + frame) % 6]
        if alpha:
            color += ("ff", "ff", "ff", "ff", "80", "00")[i]
        image.paste(color, (x, y, x + 16, y + 16))
    return image


def encode(name, frames, *options):
    run(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24",
         "-s", "48x32", "-r", "25", "-i", "pipe:0", "-threads", "1",
         *options, OUT / name], input=b"".join(f.tobytes() for f in frames), check=True)


def box(kind, body):
    return pack(">I4s", 8 + len(body), kind) + body


def heic():
    # Reuse the first intra sample and the HEVC configuration from the sequence.
    data = (OUT / "sequence.heif").read_bytes()

    def payload(kind):
        start = data.index(kind) - 4
        length, = unpack_from(">I", data, start)
        return data[start + 8:start + length]

    sizes = payload(b"stsz")
    size = unpack_from(">I", sizes, 4)[0] or unpack_from(">I", sizes, 12)[0]
    sample = payload(b"mdat")[:size]
    ftyp = box(b"ftyp", b"heic\0\0\0\0mif1heic")
    flags = bytes(4)
    handler = box(b"hdlr", bytes(8) + b"pict" + bytes(13))
    primary = box(b"pitm", flags + pack(">H", 1))
    info = box(b"infe", pack(">IHH4sB", 2 << 24, 1, 0, b"hvc1", 0))
    items = box(b"iinf", flags + pack(">H", 1) + info)
    props = box(b"ispe", flags + pack(">II", *SIZE)) + box(b"hvcC", payload(b"hvcC"))
    assoc = box(b"ipma", flags + pack(">IHBBB", 1, 1, 2, 1, 0x82))
    properties = box(b"iprp", box(b"ipco", props) + assoc)

    def meta(offset):
        location = box(b"iloc", flags + pack(">HHHHHII", 0x4400, 1, 1, 0, 1, offset, size))
        return box(b"meta", flags + handler + primary + location + items + properties)

    offset = len(ftyp) + len(meta(0)) + 8
    (OUT / "chart.heic").write_bytes(ftyp + meta(offset) + box(b"mdat", sample))


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    frames = [chart(i) for i in range(3)]
    rgb, rgba = frames[0], chart(alpha=True)
    rgb.save(OUT / "chart.jpg", quality=100, subsampling=0)
    rgb.convert("CMYK").save(OUT / "cmyk.jpg", quality=100, subsampling=0)
    rgb.save(OUT / "progressive.jpg", quality=100, subsampling=0, progressive=True)
    rgb.save(OUT / "chart.bmp")
    rgb.save(OUT / "chart.gif")
    rgba.save(OUT / "chart.png")
    rgba.save(OUT / "chart.webp", lossless=True)
    rgba.save(OUT / "chart.tiff")
    png = (OUT / "chart.png").read_bytes()
    entry = pack("<HHHBBBBHHII", 0, 1, 1, *SIZE, 0, 0, 1, 32, len(png), 22)
    (OUT / "chart.ico").write_bytes(entry + png)
    svg = ['<svg xmlns="http://www.w3.org/2000/svg" width="48" height="32">']
    for i, color in enumerate(COLORS[:5]):
        opacity = ' fill-opacity="0.5"' if i == 4 else ''
        svg.append(f'  <rect x="{i%3*16}" y="{i//3*16}" width="16" height="16" fill="{color}"{opacity}/>')
    (OUT / "chart.svg").write_text("\n".join(svg + ["</svg>", ""]))

    for ext, fmt, loops in [("gif", "GIF", 1), ("apng", "PNG", 2), ("webp", "WEBP", 2)]:
        rgb.save(OUT / f"cycle.{ext}", format=fmt, save_all=True, append_images=frames[1:],
                 duration=[40, 80, 120], loop=loops, lossless=True)

    for name, images in [("chart.avif", [rgb]), ("cycle.avifs", frames)]:
        encode(name, images, "-c:v", "libaom-av1", "-crf", "0", "-pix_fmt", "gbrp",
               "-colorspace", "rgb", "-color_range", "pc", "-f", "avif")
    encode("chart.jxl", [rgb], "-c:v", "libjxl", "-distance", "0", "-update", "1")
    encode("cycle.jxl", frames, "-c:v", "libjxl_anim", "-distance", "0", "-f", "image2pipe")
    encode("sequence.heif", frames, "-c:v", "libx265", "-sws_flags", "neighbor", "-pix_fmt", "yuv420p",
           "-x265-params", "keyint=1:lossless=1:log-level=error:pools=none:info=0",
           "-tag:v", "hvc1", "-brand", "msf1", "-f", "mp4")
    heic()


if __name__ == "__main__":
    main()
