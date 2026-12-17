# SPDX-License-Identifier: GPL-3.0-only
import unittest
from pathlib import Path

from PIL import Image, ImageChops, ImageStat


class InstallerHeaderTest(unittest.TestCase):
    def test_header_shows_the_current_application_icon(self):
        tauri = Path(__file__).resolve().parents[2] / "src-tauri"
        with Image.open(tauri / "icons/icon.ico") as icon:
            mark = icon.convert("RGBA").resize((44, 44), Image.Resampling.LANCZOS)
        expected = Image.new("RGB", (44, 44), "#f3f1eb")
        expected.paste(mark, mask=mark)
        with Image.open(tauri / "installer/windows/assets/header.bmp") as header:
            actual = header.crop((99, 6, 143, 50))
        # Allow small differences in resampling between Pillow releases.
        difference = ImageStat.Stat(ImageChops.difference(expected, actual))
        self.assertLess(max(difference.rms), 1.0)


if __name__ == "__main__":
    unittest.main()
