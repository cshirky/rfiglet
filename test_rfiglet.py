"""Tests for rfiglet."""

from __future__ import annotations

import io
import os
import re
import subprocess
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

import rfiglet

ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*m")


def strip_ansi(text: str) -> str:
    return ANSI_ESCAPE_RE.sub("", text)


class ColorMathTests(unittest.TestCase):
    def test_hue_to_rgb_bounds_and_palettes(self) -> None:
        for palette in rfiglet.PALETTES:
            for hue in (0.0, 0.16, 0.33, 0.5, 0.67, 0.83, 1.0, 1.25):
                r, g, b = rfiglet.hue_to_rgb(hue, palette=palette)
                for channel in (r, g, b):
                    self.assertGreaterEqual(channel, 0)
                    self.assertLessEqual(channel, 255)

    def test_hue_zero_is_red_dominant(self) -> None:
        r, g, b = rfiglet.hue_to_rgb(0.0, palette="vibrant")
        self.assertEqual(r, 255)
        self.assertLess(g, 100)
        self.assertEqual(g, b)

    def test_rgb_to_ansi256_extremes(self) -> None:
        self.assertEqual(rfiglet.rgb_to_ansi256(0, 0, 0), 16)
        self.assertEqual(rfiglet.rgb_to_ansi256(255, 255, 255), 231)
        self.assertEqual(rfiglet.rgb_to_ansi256(255, 0, 0), 196)

    def test_ansi_prefix_modes(self) -> None:
        self.assertEqual(rfiglet.ansi_prefix(0.0, color_mode="none"), "")
        self.assertTrue(rfiglet.ansi_prefix(0.0, color_mode="truecolor").startswith("\x1b[38;2;"))
        self.assertTrue(rfiglet.ansi_prefix(0.0, color_mode="256").startswith("\x1b[38;5;"))
        self.assertEqual(rfiglet.ansi_prefix(0.0, color_mode="16"), "\x1b[91m")
        self.assertTrue(rfiglet.ansi_prefix(0.0, color_mode="16", bold=True).startswith("\x1b[1m\x1b["))


class ColorizeRainbowTests(unittest.TestCase):
    SAMPLE = "  /\\\n /  \\\n/____\\\n"

    def test_preserves_plain_text_and_trailing_newline(self) -> None:
        for direction in ("diagonal", "horizontal", "vertical"):
            for mode in ("truecolor", "256", "16", "none"):
                colored = rfiglet.colorize_rainbow(
                    self.SAMPLE,
                    direction=direction,
                    color_mode=mode,
                )
                self.assertEqual(strip_ansi(colored), self.SAMPLE)
                self.assertTrue(colored.endswith("\n"))

    def test_vertical_emits_single_color_code_per_line(self) -> None:
        colored = rfiglet.colorize_rainbow(
            "AAAA\nBBBB\nCCCC\n",
            direction="vertical",
            color_mode="truecolor",
        )
        lines = colored.splitlines()
        self.assertEqual(len(lines), 3)
        for line in lines:
            codes = ANSI_ESCAPE_RE.findall(line)
            # One color code at start of non-space text + one reset at end.
            self.assertEqual(len(codes), 2)
            self.assertEqual(codes[-1], "\x1b[0m")
        # Each line should have a distinct color.
        first_codes = [ANSI_ESCAPE_RE.findall(line)[0] for line in lines]
        self.assertEqual(len(set(first_codes)), 3)

    def test_horizontal_changes_color_across_columns(self) -> None:
        colored = rfiglet.colorize_rainbow("ABCDEF", direction="horizontal", color_mode="truecolor")
        codes = [c for c in ANSI_ESCAPE_RE.findall(colored) if c != "\x1b[0m"]
        self.assertEqual(len(codes), 6)
        self.assertEqual(len(set(codes)), 6)

    def test_no_color_env_disables_auto_color(self) -> None:
        with mock.patch.dict(os.environ, {"NO_COLOR": "1"}, clear=False):
            self.assertEqual(rfiglet.detect_color_mode("auto"), "none")
            self.assertEqual(rfiglet.detect_color_mode("truecolor"), "truecolor")


class CliIntegrationTests(unittest.TestCase):
    def test_list_fonts_returns_standard(self) -> None:
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = rfiglet.main(["--list-fonts"])
        self.assertEqual(rc, 0)
        fonts = buf.getvalue().splitlines()
        self.assertIn("standard", fonts)

    def test_cli_renders_text_with_ansi(self) -> None:
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = rfiglet.main(["-f", "slant", "--color-mode", "truecolor", "Hello"])
        self.assertEqual(rc, 0)
        out = buf.getvalue()
        self.assertIn("\x1b[38;2;", out)
        self.assertIn("\x1b[0m", out)
        # Stripped output must match plain figlet output.
        plain = rfiglet.render_figlet("Hello", font="slant", width=80)
        self.assertEqual(strip_ansi(out), plain)

    def test_cli_stdin_piping(self) -> None:
        script = Path(__file__).resolve().parent / "rfiglet"
        proc = subprocess.run(
            [str(script), "-f", "mini", "--color-mode", "256"],
            input="Hi\n",
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("\x1b[38;5;", proc.stdout)
        plain = rfiglet.render_figlet("Hi", font="mini", width=80)
        self.assertEqual(strip_ansi(proc.stdout), plain)

    def test_invalid_font_returns_nonzero(self) -> None:
        err = io.StringIO()
        with redirect_stderr(err):
            rc = rfiglet.main(["-f", "nonexistent_font_xyz", "Hello"])
        self.assertEqual(rc, 1)
        self.assertIn("rfiglet:", err.getvalue())

    def test_leading_dash_text(self) -> None:
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = rfiglet.main(["-f", "mini", "--color-mode", "none", "--", "-hi"])
        self.assertEqual(rc, 0)
        self.assertEqual(buf.getvalue(), rfiglet.render_figlet("-hi", font="mini", width=80))


if __name__ == "__main__":
    unittest.main()
