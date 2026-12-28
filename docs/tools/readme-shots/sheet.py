"""Contact sheet: sheet.py OUT.jpg COLS IMG... ; each cell labelled with its file name."""
import sys, os
from PIL import Image, ImageDraw, ImageFont
out, cols, files = sys.argv[1], int(sys.argv[2]), sys.argv[3:]
cell, pad, label = 420, 12, 26
rows = (len(files) + cols - 1) // cols
sheet = Image.new("RGB", (cols * (cell + pad) + pad, rows * (cell + pad + label) + pad), (32, 32, 32))
draw = ImageDraw.Draw(sheet)
try:
    font = ImageFont.truetype("/System/Library/Fonts/Helvetica.ttc", 16)
except OSError:
    font = ImageFont.load_default()
for i, f in enumerate(files):
    im = Image.open(f); im.thumbnail((cell, cell))
    x = pad + (i % cols) * (cell + pad); y = pad + (i // cols) * (cell + pad + label)
    sheet.paste(im, (x + (cell - im.width) // 2, y + (cell - im.height) // 2))
    draw.text((x, y + cell + 4), os.path.splitext(os.path.basename(f))[0], fill=(220, 220, 220), font=font)
sheet.save(out, quality=88)
