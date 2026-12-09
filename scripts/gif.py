# Draws the frames from scripts/gif-frames.ts as PNGs: block and box glyphs as exact rectangles,
# everything else with a monospace font (GIF_FONT, GIF_FONT_BOLD). Needs Pillow.
import json, sys, os
from PIL import Image, ImageDraw, ImageFont

src, outdir = sys.argv[1], sys.argv[2]
os.makedirs(outdir, exist_ok=True)
FONT = os.environ.get("GIF_FONT", "DejaVuSansMono.ttf")
BOLD = os.environ.get("GIF_FONT_BOLD", "DejaVuSansMono-Bold.ttf")
SIZE = 15
font, bold = ImageFont.truetype(FONT, SIZE), ImageFont.truetype(BOLD, SIZE)
CW = round(font.getlength("M"))
CH = round(SIZE * 1.3)
ASC = font.getmetrics()[0]
PAD = 18
BG = "#0b0f10"
FGD = "#d5d9d6"
EIGHTHS = {c: i + 1 for i, c in enumerate("▏▎▍▌▋▊▉")}

def col(c, default):
    return default if c in ("default", "", None) else c

for index, line in enumerate(open(src)):
    frame = json.loads(line)
    rows, cols = len(frame), len(frame[0])
    img = Image.new("RGB", (cols * CW + PAD * 2, rows * CH + PAD * 2), BG)
    d = ImageDraw.Draw(img)
    for y, row in enumerate(frame):
        for x, (ch, fg, bg, b) in enumerate(row):
            fg, bg = col(fg, FGD), col(bg, BG)
            x0, y0 = PAD + x * CW, PAD + y * CH
            x1, y1 = x0 + CW, y0 + CH
            d.rectangle([x0, y0, x1 - 1, y1 - 1], fill=bg)
            mx, my = x0 + CW // 2, y0 + CH // 2
            if ch in ("", " "):
                continue
            if ch == "▀":
                d.rectangle([x0, y0, x1 - 1, y0 + CH // 2 - 1], fill=fg)
            elif ch == "▄":
                d.rectangle([x0, y0 + CH // 2, x1 - 1, y1 - 1], fill=fg)
            elif ch == "█":
                d.rectangle([x0, y0, x1 - 1, y1 - 1], fill=fg)
            elif ch in EIGHTHS:
                w = round(CW * EIGHTHS[ch] / 8)
                d.rectangle([x0, y0, x0 + w - 1, y1 - 1], fill=fg)
            elif ch == "─":
                d.line([x0, my, x1 - 1, my], fill=fg)
            elif ch == "╴":
                d.line([x0, my, mx, my], fill=fg)
            elif ch == "│":
                d.line([mx, y0, mx, y1 - 1], fill=fg)
            elif ch == "┌":
                d.line([mx, my, x1 - 1, my], fill=fg); d.line([mx, my, mx, y1 - 1], fill=fg)
            elif ch == "┐":
                d.line([x0, my, mx, my], fill=fg); d.line([mx, my, mx, y1 - 1], fill=fg)
            elif ch == "└":
                d.line([mx, y0, mx, my], fill=fg); d.line([mx, my, x1 - 1, my], fill=fg)
            elif ch == "┘":
                d.line([x0, my, mx, my], fill=fg); d.line([mx, y0, mx, my], fill=fg)
            else:
                d.text((x0, y0 + (CH - SIZE) // 2 - 1), ch, font=bold if b else font, fill=fg)
    img.save(f"{outdir}/f{index:04d}.png")
print(cols * CW + PAD * 2, rows * CH + PAD * 2, CW, CH)
