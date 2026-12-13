#!/usr/bin/env python3
"""Fail on hidden or deceptive Unicode characters in text files.

Defends against "Trojan Source" (CVE-2021-42574: bidirectional control
characters that make code render differently from how it compiles),
invisible characters (zero-width spaces, word joiners, stray BOMs, Unicode
tag characters, variation-selector runs used to smuggle hidden payloads) and
stray control characters.

Intentional non-ASCII text is fine: German umlauts, typographic quotes,
dashes and emoji (including ZWJ sequences, keycaps, skin tones and flag tag
sequences) pass. Only the dangerous classes below fail.

Usage:
    scripts/check-hidden-chars.py                 # all files tracked by git
    scripts/check-hidden-chars.py --changed main  # files changed since <ref>
    scripts/check-hidden-chars.py FILE...         # just these files

Exit status: 0 = clean, 1 = findings, 2 = usage error.
Python 3.8+ standard library only.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import unicodedata

# --- Character classes -----------------------------------------------------

BIDI = set(range(0x202A, 0x202F)) | set(range(0x2066, 0x206A)) | {0x200E, 0x200F, 0x061C}
ZERO_WIDTH = {0x200B, 0x200C, 0x200D, 0x2060, 0x2061, 0x2062, 0x2063, 0x2064, 0xFEFF}
OTHER_INVISIBLE = {
    0x00AD,  # soft hyphen
    0x034F,  # combining grapheme joiner
    0x115F, 0x1160, 0x3164, 0xFFA0,  # Hangul fillers (blank identifiers)
    0x17B4, 0x17B5,  # Khmer inherent vowels (invisible)
    0x180E,  # Mongolian vowel separator
    0x2028, 0x2029,  # line / paragraph separator
    0x206A, 0x206B, 0x206C, 0x206D, 0x206E, 0x206F,  # deprecated format chars
    0xFFF9, 0xFFFA, 0xFFFB,  # interlinear annotation
}
TAGS = range(0xE0000, 0xE0080)  # ASCII smuggling, except in flag sequences
VS = range(0xFE00, 0xFE10)  # variation selectors 1-16
VS_SUPPLEMENT = range(0xE0100, 0xE01F0)  # variation selectors 17-256
ALLOWED_CONTROLS = {0x09, 0x0A, 0x0D}  # tab, LF, CR

BLACK_FLAG = 0x1F3F4
CANCEL_TAG = 0xE007F


def is_pictographic(cp: int) -> bool:
    """Rough Extended_Pictographic test (stdlib has no such property)."""
    return (
        0x1F000 <= cp <= 0x1FAFF
        or 0x2600 <= cp <= 0x27BF
        or 0x2190 <= cp <= 0x21FF
        or 0x2300 <= cp <= 0x23FF
        or 0x2B00 <= cp <= 0x2BFF
        or cp in (0x00A9, 0x00AE, 0x203C, 0x2049, 0x2122, 0x2139, 0x3030, 0x303D)
    )


def classify(text: str, i: int) -> str | None:
    """Return a reason if text[i] is dangerous, else None."""
    cp = ord(text[i])
    if cp < 0x80 and cp >= 0x20 and cp != 0x7F:
        return None
    if cp in ALLOWED_CONTROLS:
        return None
    if cp < 0x20 or cp == 0x7F or 0x80 <= cp <= 0x9F:
        return "control character"
    if cp in BIDI:
        return "bidirectional control (Trojan Source)"
    if cp == 0xFEFF:
        return None if i == 0 else "byte order mark not at start of file"
    if cp == 0x200D:
        # Allowed inside emoji ZWJ sequences, e.g. family or profession emoji.
        prev = ord(text[i - 1]) if i > 0 else 0
        nxt = ord(text[i + 1]) if i + 1 < len(text) else 0
        prev_ok = is_pictographic(prev) or prev in VS or 0x1F3FB <= prev <= 0x1F3FF
        if prev_ok and is_pictographic(nxt):
            return None
        return "zero-width joiner outside an emoji sequence"
    if cp in ZERO_WIDTH:
        return "zero-width / invisible character"
    if cp in OTHER_INVISIBLE:
        return "invisible character"
    if cp in TAGS:
        # Allowed only in emoji tag sequences: U+1F3F4 tag... U+E007F.
        j = i
        while j > 0 and ord(text[j - 1]) in TAGS and ord(text[j - 1]) != CANCEL_TAG:
            j -= 1
        if j > 0 and ord(text[j - 1]) == BLACK_FLAG:
            return None
        return "Unicode tag character (hidden text)"
    if cp in VS:
        # One selector after a visible character is normal (emoji, CJK);
        # runs of selectors or selectors after whitespace hide data.
        prev = text[i - 1] if i > 0 else "\n"
        if prev.isspace() or ord(prev) in VS or ord(prev) in VS_SUPPLEMENT:
            return "variation selector without a base character"
        return None
    if cp in VS_SUPPLEMENT:
        return "supplementary variation selector (hidden data)"
    if 0xDC80 <= cp <= 0xDCFF:
        return "invalid UTF-8 byte"
    if unicodedata.category(text[i]) in ("Co", "Cn", "Cs"):
        return "private-use or unassigned code point"
    return None


# --- File handling ---------------------------------------------------------


def read_text(path: str) -> str | None:
    """Return the file as text, or None for binary files.

    Invalid UTF-8 is decoded with surrogate escapes, so it is still scanned
    and the stray bytes are reported (as code points U+DC80-U+DCFF).
    """
    try:
        with open(path, "rb") as fh:
            data = fh.read()
    except (IsADirectoryError, FileNotFoundError):
        return None
    if b"\x00" in data[:8192]:
        return None
    return data.decode("utf-8", "surrogateescape")


def check_file(path: str) -> list[tuple[int, int, int, str]]:
    """Return (line, column, code point, reason) for every finding."""
    text = read_text(path)
    if text is None:
        return []
    findings = []
    line, col = 1, 0
    for i, ch in enumerate(text):
        col += 1
        reason = classify(text, i)
        if reason:
            findings.append((line, col, ord(ch), reason))
        if ch == "\n":
            line, col = line + 1, 0
    return findings


def git_files(changed_since: str | None) -> list[str]:
    if changed_since:
        cmd = ["git", "diff", "--name-only", "--diff-filter=ACMR", "-z", f"{changed_since}...HEAD"]
    else:
        cmd = ["git", "ls-files", "-z"]
    out = subprocess.run(cmd, check=True, capture_output=True).stdout
    return [p for p in out.decode("utf-8", "surrogateescape").split("\0") if p]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("files", nargs="*", help="files to check (default: all tracked files)")
    parser.add_argument("--changed", metavar="REF", help="only files changed since REF (merge base)")
    args = parser.parse_args(argv)
    if args.files and args.changed:
        parser.error("give either files or --changed, not both")

    files = args.files or git_files(args.changed)
    annotate = os.environ.get("GITHUB_ACTIONS") == "true"
    total = 0
    for path in files:
        for line, col, cp, reason in check_file(path):
            total += 1
            name = unicodedata.name(chr(cp), "<unnamed>")
            msg = f"U+{cp:04X} {name}: {reason}"
            print(f"{path}:{line}:{col}: {msg}")
            if annotate:
                print(f"::error file={path},line={line},col={col}::{msg}")
    if total:
        print(f"\n{total} hidden or deceptive character(s) found.", file=sys.stderr)
        print("If one is intentional, write it as an escape (e.g. \\u{200b}).", file=sys.stderr)
        return 1
    print(f"OK: {len(files)} file(s) checked, no hidden characters.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
