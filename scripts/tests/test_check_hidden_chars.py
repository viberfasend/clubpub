"""Tests for scripts/check-hidden-chars.py.

Run: python3 -m unittest discover -s scripts/tests

Dangerous samples are written as escapes and generated at test time, so the
repository itself never contains them (CI scans every tracked file).
"""

import importlib.util
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "..", "check-hidden-chars.py")
OK_FIXTURE = os.path.join(HERE, "..", "fixtures", "hidden-chars-ok.md")

spec = importlib.util.spec_from_file_location("check_hidden_chars", SCRIPT)
chk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(chk)

# Built with chr() so this file contains no raw dangerous characters.
RLO, LRI, PDI = chr(0x202E), chr(0x2066), chr(0x2069)

BAD = {
    "trojan source RLO": 'let access = "user' + RLO + " " + LRI + "// admin" + PDI + LRI + '";\n',
    "LRI/PDI isolates": "/* " + LRI + " */ x" + PDI + "\n",
    "right-to-left mark": "a" + chr(0x200F) + "b\n",
    "arabic letter mark": "a" + chr(0x061C) + "b\n",
    "zero-width space": "if is_admin" + chr(0x200B) + " {}\n",
    "zero-width non-joiner": "a" + chr(0x200C) + "b\n",
    "ZWJ between letters": "a" + chr(0x200D) + "b\n",
    "word joiner": "a" + chr(0x2060) + "b\n",
    "BOM in the middle": "fn main() {}\n" + chr(0xFEFF) + "// x\n",
    "soft hyphen": "pass" + chr(0x00AD) + "word\n",
    "hangul filler": "let " + chr(0x3164) + " = 1;\n",
    "line separator": "// a" + chr(0x2028) + "b\n",
    "tag characters (ASCII smuggling)": "hi" + chr(0xE0069) + chr(0xE0067) + chr(0xE006E) + "\n",
    "variation selector run": "x" + chr(0xFE00) + chr(0xFE01) + chr(0xFE02) + "\n",
    "supplementary variation selector": "x" + chr(0xE0100) + "\n",
    "escape control": "ok" + chr(0x1B) + "[31m\n",
    "backspace control": "abc" + chr(0x08) + "\n",
    "C1 control": "a" + chr(0x85) + "b\n",
    "private use": "a" + chr(0xE000) + "b\n",
}


class CheckHiddenChars(unittest.TestCase):
    def write(self, text: str, encoding: str = "utf-8") -> str:
        fd, path = tempfile.mkstemp(suffix=".rs")
        with os.fdopen(fd, "wb") as fh:
            fh.write(text.encode(encoding) if isinstance(text, str) else text)
        self.addCleanup(os.remove, path)
        return path

    def test_ok_fixture_passes(self):
        self.assertEqual(chk.check_file(OK_FIXTURE), [])

    def test_leading_bom_passes(self):
        self.assertEqual(chk.check_file(self.write(chr(0xFEFF) + "fn main() {}\n")), [])

    def test_plain_ascii_with_tabs_and_crlf_passes(self):
        self.assertEqual(chk.check_file(self.write("a\tb\r\nc\n")), [])

    def test_dangerous_classes_fail(self):
        for label, text in BAD.items():
            with self.subTest(label):
                self.assertNotEqual(chk.check_file(self.write(text)), [], label)

    def test_position_is_reported(self):
        findings = chk.check_file(self.write("ok\nab" + RLO + "c\n"))
        self.assertEqual([(f[0], f[1], f[2]) for f in findings], [(2, 3, 0x202E)])

    def test_invalid_utf8_is_reported(self):
        self.assertNotEqual(chk.check_file(self.write(b"abc \xe2\x80 \n")), [])

    def test_binary_is_skipped(self):
        self.assertEqual(chk.check_file(self.write(b"\x89PNG\x00\x00\xe2\x80\xae")), [])

    def test_main_exit_codes(self):
        self.assertEqual(chk.main([OK_FIXTURE]), 0)
        self.assertEqual(chk.main([self.write(BAD["trojan source RLO"])]), 1)


if __name__ == "__main__":
    unittest.main()
