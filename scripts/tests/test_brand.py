"""The committed brand files are what scripts/brand.py draws, and the README shows files that exist."""

import re
import sys
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "scripts"))

import brand  # noqa: E402


class Brand(unittest.TestCase):
    def test_the_files_on_disk_are_the_generator_s(self):
        self.assertEqual(brand.stale(), [], "run: python scripts/brand.py")

    def test_every_file_is_well_formed_and_fetches_nothing(self):
        for name, content in brand.files().items():
            root = ET.fromstring(content)
            self.assertTrue(root.tag.endswith("svg"), name)
            self.assertNotIn("<image", content, name)
            self.assertNotIn("@import", content, name)
            self.assertNotIn("<style", content, name)

    def test_the_web_interface_uses_the_sheet_s_colours(self):
        style = (ROOT / "crates/api/src/web/style.css").read_text(encoding="utf-8")
        for colour in (brand.NIGHT, brand.CYAN):
            self.assertIn(colour, style)

    def test_the_readme_s_pictures_exist(self):
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        shown = re.findall(r'(?:src|srcset)="(docs/[^"]+)"', readme)
        self.assertTrue(shown)
        for target in shown:
            self.assertTrue((ROOT / target).is_file(), target)


if __name__ == "__main__":
    unittest.main()
