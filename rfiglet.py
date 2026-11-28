#!/usr/bin/env python3
"""rfiglet: Render text in a FIGlet font with rainbow ANSI colors."""

from __future__ import annotations

import argparse
import colorsys
import os
import random
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Sequence

PALETTES: dict[str, tuple[float, float]] = {
    "vibrant": (0.82, 1.0),
    "neon": (1.0, 1.0),
    "pastel": (0.45, 1.0),
}

ANSI_16_RAINBOW: tuple[int, ...] = (
    91,  # bright red
    93,  # bright yellow
    92,  # bright green
    96,  # bright cyan
    94,  # bright blue
    95,  # bright magenta
)

ALIGN_FLAGS: dict[str, str] = {
    "left": "-l",
    "center": "-c",
    "right": "-r",
}


class FigletError(RuntimeError):
    """Raised when FIGlet is unavailable or fails to render."""


def find_figlet() -> str:
    """Locate the figlet binary on PATH."""
    binary = shutil.which("figlet")
    if not binary:
        raise FigletError(
            "Could not find 'figlet' on PATH. Install it (e.g. 'sudo apt install figlet') and try again."
        )
    return binary


def get_font_dir(figlet_bin: str | None = None) -> Path | None:
    """Return FIGlet's default font directory via `figlet -I2`."""
    binary = figlet_bin or find_figlet()
    result = subprocess.run(
        [binary, "-I2"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        return None
    font_dir = Path(result.stdout.strip())
    return font_dir if font_dir.is_dir() else None


def list_fonts(figlet_bin: str | None = None) -> list[str]:
    """Return a sorted list of installed FIGlet font names."""
    font_dir = get_font_dir(figlet_bin)
    if not font_dir:
        return []
    return sorted(p.stem for p in font_dir.glob("*.flf"))


def render_figlet(
    text: str,
    *,
    font: str = "standard",
    width: int | None = None,
    align: str = "left",
    figlet_bin: str | None = None,
) -> str:
    """Render `text` into ASCII art using the `figlet` command."""
    binary = figlet_bin or find_figlet()
    cmd = [binary, "-f", font, ALIGN_FLAGS[align]]
    if width is not None:
        cmd.extend(["-w", str(width)])

    result = subprocess.run(
        cmd,
        input=text,
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        stderr = result.stderr.strip() or f"figlet exited with status {result.returncode}"
        raise FigletError(stderr)
    return result.stdout


def detect_color_mode(requested: str = "auto") -> str:
    """Resolve 'auto' to 'truecolor', '256', '16', or 'none'."""
    if requested != "auto":
        return requested
    if os.environ.get("NO_COLOR"):
        return "none"
    colorterm = os.environ.get("COLORTERM", "").lower()
    if colorterm in ("truecolor", "24bit"):
        return "truecolor"
    term = os.environ.get("TERM", "").lower()
    if term == "dumb":
        return "none"
    if any(token in term for token in ("truecolor", "24bit", "kitty", "alacritty", "wezterm")):
        return "truecolor"
    if "256color" in term or term.startswith(("xterm", "screen", "tmux", "rxvt")):
        return "truecolor"
    return "16"


def hue_to_rgb(hue: float, palette: str = "vibrant") -> tuple[int, int, int]:
    """Convert a hue in [0, 1) to an 8-bit RGB triple using the chosen palette."""
    saturation, value = PALETTES[palette]
    r, g, b = colorsys.hsv_to_rgb(hue % 1.0, saturation, value)
    return (int(round(r * 255)), int(round(g * 255)), int(round(b * 255)))


def rgb_to_ansi256(r: int, g: int, b: int) -> int:
    """Approximate an RGB triple on the 6x6x6 xterm 256-color cube."""
    r6 = int(round((r / 255.0) * 5))
    g6 = int(round((g / 255.0) * 5))
    b6 = int(round((b / 255.0) * 5))
    return 16 + 36 * r6 + 6 * g6 + b6


def ansi_prefix(hue: float, *, color_mode: str, palette: str = "vibrant", bold: bool = False) -> str:
    """Return the ANSI escape sequence for the given hue and color mode."""
    if color_mode == "none":
        return ""
    bold_code = "\x1b[1m" if bold else ""
    if color_mode == "truecolor":
        r, g, b = hue_to_rgb(hue, palette=palette)
        return f"{bold_code}\x1b[38;2;{r};{g};{b}m"
    if color_mode == "256":
        r, g, b = hue_to_rgb(hue, palette=palette)
        return f"{bold_code}\x1b[38;5;{rgb_to_ansi256(r, g, b)}m"
    if color_mode == "16":
        idx = int((hue % 1.0) * len(ANSI_16_RAINBOW)) % len(ANSI_16_RAINBOW)
        return f"{bold_code}\x1b[{ANSI_16_RAINBOW[idx]}m"
    raise ValueError(f"Unsupported color mode: {color_mode}")


def colorize_rainbow(
    art: str,
    *,
    direction: str = "diagonal",
    cycles: float = 1.0,
    offset_degrees: float = 0.0,
    palette: str = "vibrant",
    color_mode: str = "truecolor",
    bold: bool = False,
) -> str:
    """Apply a rainbow ANSI color gradient to multi-line ASCII art."""
    if not art or color_mode == "none":
        return art

    has_trailing_newline = art.endswith("\n")
    lines = art.splitlines()
    if not lines:
        return art

    height = len(lines)
    max_width = max((len(line.rstrip()) for line in lines), default=1) or 1
    non_empty_rows = [idx for idx, line in enumerate(lines) if line.strip()]
    row_min = non_empty_rows[0] if non_empty_rows else 0
    row_span = (non_empty_rows[-1] - row_min + 1) if non_empty_rows else height
    diag_span = max(max_width + row_span * 2, 1)
    offset = (offset_degrees % 360.0) / 360.0

    colored_lines: list[str] = []
    for row, line in enumerate(lines):
        if not line.strip():
            colored_lines.append(line)
            continue

        parts: list[str] = []
        rel_row = row - row_min
        last_prefix: str | None = None

        for col, ch in enumerate(line):
            if ch == " ":
                parts.append(ch)
                continue

            if direction == "horizontal":
                progress = col / max_width
            elif direction == "vertical":
                progress = rel_row / max(row_span, 1)
            elif direction == "diagonal":
                progress = (col + rel_row * 2) / diag_span
            else:
                raise ValueError(f"Unsupported direction: {direction}")

            hue = (progress * cycles + offset) % 1.0
            prefix = ansi_prefix(hue, color_mode=color_mode, palette=palette, bold=bold)
            if prefix != last_prefix:
                parts.append(prefix)
                last_prefix = prefix
            parts.append(ch)

        if last_prefix is not None:
            parts.append("\x1b[0m")
        colored_lines.append("".join(parts))

    rendered = "\n".join(colored_lines)
    if has_trailing_newline:
        rendered += "\n"
    return rendered


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="rfiglet",
        description="Render a string in a FIGlet font with rainbow ANSI colors.",
        epilog=(
            "Examples:\n"
            "  rfiglet 'Hello World'\n"
            "  rfiglet -f slant -d horizontal --bold 'Rainbow!'\n"
            "  echo 'Piped input' | rfiglet -f big --palette neon\n"
            "  rfiglet --list-fonts"
        ),
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "text",
        nargs="*",
        help="Text to render. Reads from stdin when omitted.",
    )
    parser.add_argument(
        "-f",
        "--font",
        default="standard",
        help="FIGlet font name or path to a .flf file (default: standard).",
    )
    parser.add_argument(
        "-d",
        "--direction",
        choices=("diagonal", "horizontal", "vertical"),
        default="diagonal",
        help="Rainbow gradient direction (default: diagonal).",
    )
    parser.add_argument(
        "-p",
        "--palette",
        choices=tuple(PALETTES.keys()),
        default="vibrant",
        help="Rainbow color palette (default: vibrant).",
    )
    parser.add_argument(
        "-c",
        "--cycles",
        type=float,
        default=1.0,
        help="Number of full rainbow cycles across the output (default: 1.0).",
    )
    parser.add_argument(
        "-o",
        "--offset",
        type=float,
        default=0.0,
        help="Starting hue offset in degrees, 0-360 (default: 0).",
    )
    parser.add_argument(
        "-r",
        "--random-offset",
        action="store_true",
        help="Start the rainbow at a random hue offset.",
    )
    parser.add_argument(
        "-w",
        "--width",
        type=int,
        default=None,
        help="Output width in columns (default: terminal width or 80).",
    )
    parser.add_argument(
        "-a",
        "--align",
        choices=("left", "center", "right"),
        default="left",
        help="Text alignment (default: left).",
    )
    parser.add_argument(
        "--bold",
        action="store_true",
        help="Render characters in bold.",
    )
    parser.add_argument(
        "--color-mode",
        choices=("auto", "truecolor", "256", "16", "none"),
        default="auto",
        help="ANSI color depth (default: auto).",
    )
    parser.add_argument(
        "--list-fonts",
        action="store_true",
        help="List all installed FIGlet fonts and exit.",
    )
    parser.add_argument(
        "--preview",
        action="store_true",
        help="Preview all installed FIGlet fonts with rainbow colors.",
    )
    return parser


def resolve_width(explicit_width: int | None) -> int:
    if explicit_width is not None:
        return explicit_width
    if sys.stdout.isatty():
        return shutil.get_terminal_size(fallback=(80, 24)).columns
    return 80


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.cycles <= 0:
        parser.error("--cycles must be greater than 0")
    if args.width is not None and args.width < 1:
        parser.error("--width must be a positive integer")

    try:
        figlet_bin = find_figlet()

        if args.list_fonts:
            fonts = list_fonts(figlet_bin)
            if not fonts:
                print("No FIGlet fonts found.", file=sys.stderr)
                return 1
            for font in fonts:
                print(font)
            return 0

        color_mode = detect_color_mode(args.color_mode)
        offset = random.uniform(0.0, 360.0) if args.random_offset else args.offset
        width = resolve_width(args.width)

        if args.preview:
            fonts = list_fonts(figlet_bin)
            if not fonts:
                print("No FIGlet fonts found.", file=sys.stderr)
                return 1
            sample = " ".join(args.text) if args.text else None
            for font in fonts:
                print(f"=== {font} ===")
                art = render_figlet(
                    sample or font,
                    font=font,
                    width=width,
                    align=args.align,
                    figlet_bin=figlet_bin,
                )
                sys.stdout.write(
                    colorize_rainbow(
                        art,
                        direction=args.direction,
                        cycles=args.cycles,
                        offset_degrees=offset,
                        palette=args.palette,
                        color_mode=color_mode,
                        bold=args.bold,
                    )
                )
            return 0

        if args.text:
            text = " ".join(args.text)
        elif not sys.stdin.isatty():
            text = sys.stdin.read().rstrip("\r\n")
        else:
            parser.error("provide text as an argument or pipe it via stdin")

        if not text:
            return 0

        art = render_figlet(
            text,
            font=args.font,
            width=width,
            align=args.align,
            figlet_bin=figlet_bin,
        )
        colored = colorize_rainbow(
            art,
            direction=args.direction,
            cycles=args.cycles,
            offset_degrees=offset,
            palette=args.palette,
            color_mode=color_mode,
            bold=args.bold,
        )
        sys.stdout.write(colored)
        return 0
    except FigletError as exc:
        print(f"rfiglet: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
