# Generates the Lately Android launcher icons from the source logo image.
# Usage (from the project root):
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools/android-icons.ps1
# Output:
#   assets/icon.png                     1024x1024 master icon (for [bundle] icon)
#   assets/android-icon/mipmap-*/        legacy + adaptive foreground icons
Add-Type -AssemblyName System.Drawing

$code = @"
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;

public static class LatelyIcons
{
    static Bitmap Scale(Bitmap src, int size)
    {
        var bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.Clear(Color.Transparent);
            g.DrawImage(src, new Rectangle(0, 0, size, size));
        }
        return bmp;
    }

    // Draw an image at 90% centered on the same size canvas. The background
    // stays the same size; the logo artwork inside it is smaller.
    static Bitmap ScaleArtwork90(Bitmap src, bool keepBase)
    {
        int size = src.Width;
        var bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.SmoothingMode = SmoothingMode.HighQuality;
            if (keepBase)
            {
                g.DrawImage(src, new Rectangle(0, 0, size, size));
            }
            else
            {
                g.Clear(Color.Transparent);
            }
            int inner = (int)Math.Round(size * 0.9);
            int offset = (size - inner) / 2;
            g.DrawImage(src, new Rectangle(offset, offset, inner, inner));
        }
        return bmp;
    }

    // White logo on a transparent background, built from the white-on-black source.
    static Bitmap Foreground(Bitmap src)
    {
        int w = src.Width, h = src.Height;
        var fg = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        var rect = new Rectangle(0, 0, w, h);
        var srcData = src.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        var dstData = fg.LockBits(rect, ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        var bytes = new byte[srcData.Stride * h];
        System.Runtime.InteropServices.Marshal.Copy(srcData.Scan0, bytes, 0, bytes.Length);
        for (int y = 0; y < h; y++)
        {
            for (int x = 0; x < w; x++)
            {
                int i = y * srcData.Stride + x * 4;
                byte b = bytes[i], g = bytes[i + 1], r = bytes[i + 2];
                byte lum = (byte)Math.Max(r, Math.Max(g, b));
                bytes[i] = 255; bytes[i + 1] = 255; bytes[i + 2] = 255; bytes[i + 3] = lum;
            }
        }
        System.Runtime.InteropServices.Marshal.Copy(bytes, 0, dstData.Scan0, bytes.Length);
        src.UnlockBits(srcData);
        fg.UnlockBits(dstData);
        return fg;
    }

    public static void Run(string srcPath, string root)
    {
        using (var src = new Bitmap(srcPath))
        {
            string assets = Path.Combine(root, "assets");
            string android = Path.Combine(assets, "android-icon");
            Directory.CreateDirectory(android);

            using (var master = Scale(src, 1024))
                master.Save(Path.Combine(assets, "icon.png"), ImageFormat.Png);

            using (var fg = Foreground(src))
            {
                string[] names = { "mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi" };
                double[] scale = { 1.0, 1.5, 2.0, 3.0, 4.0 };
                for (int k = 0; k < names.Length; k++)
                {
                    string dir = Path.Combine(android, "mipmap-" + names[k]);
                    Directory.CreateDirectory(dir);
                    int legacy = (int)Math.Round(48 * scale[k]);
                    int adaptive = (int)Math.Round(108 * scale[k]);
                    using (var icon = ScaleArtwork90(Scale(src, legacy), true))
                        icon.Save(Path.Combine(dir, "ic_launcher.png"), ImageFormat.Png);
                    using (var fgScaled = ScaleArtwork90(Scale(fg, adaptive), false))
                        fgScaled.Save(Path.Combine(dir, "ic_launcher_foreground.png"), ImageFormat.Png);
                }
            }
        }
    }
}
"@

Add-Type -TypeDefinition $code -ReferencedAssemblies System.Drawing
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root "assets/logo-source.png"
if (-not (Test-Path $src)) { throw "Source logo not found: $src" }
[LatelyIcons]::Run($src, $root)
Write-Output "Icons written to $(Join-Path $root 'assets')"
Get-ChildItem (Join-Path $root "assets/android-icon") -Recurse -File | ForEach-Object { $_.FullName.Substring($root.Length + 1) }
