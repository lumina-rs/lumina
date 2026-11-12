#!/usr/bin/env python3
"""Draws a text calibration sheet with Pango and cairo over FreeType: the
text GTK applications on a Linux desktop show.

    text_reference_pango.py <manifest.json> <pixels> <grayscale|subpixel>

Run by `tests/text_calibration.rs`, which documents the manifest and the
pixels written back. Each face is hinted as fontconfig configures it on this
machine; whether a desktop antialiases by LCD subpixels is its own setting
(GSettings, KDE's, Xresources), which a bare cairo surface does not see, so
the caller states it. Hint metrics are off, as GTK 4 and browsers lay text
out: glyph advances are the font's own, not rounded to whole pixels.

Needs python-gobject, Pango and pycairo; exits 69 without them.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile

# sysexits' EX_UNAVAILABLE: the harness reports it and measures the rest.
UNAVAILABLE = 69

HINT_STYLES = {"0": "none", "1": "slight", "2": "medium", "3": "full"}


def fontconfig_of(fonts, scratch):
    """A fontconfig file that knows only `fonts`, the sheet's own files, so a
    family resolves to the file every other renderer draws from, and keeps
    the machine's rendering rules."""
    font_dir = os.path.join(scratch, "fonts")
    os.mkdir(font_dir)
    for index, font in enumerate(fonts):
        extension = os.path.splitext(font["file"])[1]
        shutil.copy(font["file"], os.path.join(font_dir, f"{index}{extension}"))
    path = os.path.join(scratch, "fonts.conf")
    with open(path, "w", encoding="utf-8") as conf:
        conf.write(
            '<?xml version="1.0"?>\n'
            '<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">\n'
            "<fontconfig>\n"
            f"  <dir>{font_dir}</dir>\n"
            f"  <cachedir>{os.path.join(scratch, 'cache')}</cachedir>\n"
            '  <include ignore_missing="yes">/etc/fonts/conf.d</include>\n'
            "</fontconfig>\n"
        )
    return path


def hint_styles(fonts):
    """The hint style fontconfig gives each face, for the description."""
    styles = set()
    for font in fonts:
        pattern = f"{font['family']}:weight={font['weight']}"
        try:
            style = subprocess.run(
                ["fc-match", "-f", "%{hintstyle}", pattern],
                capture_output=True, text=True, check=True,
            ).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            return "fontconfig's hinting"
        styles.add(HINT_STYLES.get(style, "fontconfig's default"))
    return "hint style " + "/".join(sorted(styles))


def main():
    if len(sys.argv) != 4 or sys.argv[3] not in ("grayscale", "subpixel"):
        sys.exit(__doc__)
    manifest_path, pixels_path, antialias = sys.argv[1:]
    with open(manifest_path, encoding="utf-8") as manifest:
        sheet = json.load(manifest)

    with tempfile.TemporaryDirectory() as scratch:
        # Before Pango loads: fontconfig reads its configuration once.
        os.environ["FONTCONFIG_FILE"] = fontconfig_of(sheet["fonts"], scratch)
        try:
            import cairo
            import gi

            gi.require_version("Pango", "1.0")
            gi.require_version("PangoCairo", "1.0")
            from gi.repository import Pango, PangoCairo
        except (ImportError, ValueError) as error:
            print(f"Pango and cairo are not available to python3: {error}", file=sys.stderr)
            sys.exit(UNAVAILABLE)

        options = cairo.FontOptions()
        options.set_antialias(
            cairo.ANTIALIAS_GRAY if antialias == "grayscale" else cairo.ANTIALIAS_SUBPIXEL
        )
        options.set_subpixel_order(cairo.SUBPIXEL_ORDER_RGB)
        options.set_hint_metrics(cairo.HINT_METRICS_OFF)

        scale = sheet["scale"]
        with open(pixels_path, "wb") as pixels:
            for cell in sheet["cells"]:
                width, height = cell["width"] * scale, cell["height"] * scale
                surface = cairo.ImageSurface(cairo.FORMAT_RGB24, width, height)
                context = cairo.Context(surface)
                context.set_source_rgb(*(channel / 255 for channel in cell["paper"]))
                context.paint()
                context.scale(scale, scale)

                layout = PangoCairo.create_layout(context)
                PangoCairo.context_set_font_options(layout.get_context(), options)
                description = Pango.FontDescription()
                description.set_family(cell["family"])
                description.set_weight(Pango.Weight(cell["weight"]))
                description.set_absolute_size(cell["size"] * Pango.SCALE)
                loaded = layout.get_context().load_font(description)
                family = loaded.describe().get_family() if loaded else None
                if family != cell["family"]:
                    sys.exit(f"{cell['family']} would draw as {family}")
                layout.set_font_description(description)
                layout.set_text(cell["text"], -1)

                context.set_source_rgb(*(channel / 255 for channel in cell["ink"]))
                context.move_to(cell["x"], cell["y"])
                PangoCairo.show_layout_line(context, layout.get_line_readonly(0))

                # cairo's RGB24 is native-endian xRGB with no row padding at
                # four bytes a pixel: B, G, R, x on the machines this runs on.
                surface.flush()
                bgrx = bytes(surface.get_data())
                if sys.byteorder != "little" or len(bgrx) != width * height * 4:
                    sys.exit("cairo's pixels are not laid out as expected")
                rgba = bytearray(len(bgrx))
                rgba[0::4] = bgrx[2::4]
                rgba[1::4] = bgrx[1::4]
                rgba[2::4] = bgrx[0::4]
                rgba[3::4] = b"\xff" * (width * height)
                pixels.write(rgba)

        print(
            f"Pango {Pango.version_string()} + cairo {cairo.cairo_version_string()}, "
            f"{antialias}, {hint_styles(sheet['fonts'])}"
        )


if __name__ == "__main__":
    main()
