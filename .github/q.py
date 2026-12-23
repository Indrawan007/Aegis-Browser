import glob
from PIL import Image
for f in glob.glob("shot*.png"):
    Image.open(f).convert("RGB").quantize(24).save(f, optimize=True)
