# Android-only helper: scales Android launcher icons after patching the dx project.
import sys
from pathlib import Path

from PIL import Image


def scale_center(img, factor=0.9, keep_base=True):
    w, h = img.size
    nw, nh = max(1, round(w * factor)), max(1, round(h * factor))
    scaled = img.resize((nw, nh), Image.LANCZOS)
    if keep_base:
        out = img.copy()
    else:
        out = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    out.paste(scaled, ((w - nw) // 2, (h - nh) // 2), scaled)
    return out


def main():
    res = Path(sys.argv[1])
    count = 0
    for density in ["mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"]:
        fg = res / f"mipmap-{density}" / "ic_launcher_foreground.png"
        legacy = res / f"mipmap-{density}" / "ic_launcher.png"
        if not fg.is_file():
            sys.exit(f"ERROR: missing icon {fg}")
        if not legacy.is_file():
            sys.exit(f"ERROR: missing icon {legacy}")
        fg_img = Image.open(fg).convert("RGBA")
        scale_center(fg_img, keep_base=False).save(fg)
        legacy_img = Image.open(legacy).convert("RGBA")
        scale_center(legacy_img, keep_base=True).save(legacy)
        count += 1
    print(f"Scaled logo artwork to 90% for {count} density sets")


if __name__ == "__main__":
    main()
