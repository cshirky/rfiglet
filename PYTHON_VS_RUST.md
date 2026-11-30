# `rfiglet`: Python vs. Rust — A Section-by-Section Comparison

This document compares two parallel, **zero-dependency** implementations of `rfiglet` — a CLI tool that renders text in any installed FIGlet font with smooth rainbow ANSI color gradients:

- **Python implementation:** [`rfiglet.py`](rfiglet.py) (412 lines, Python 3 standard library only; tests in [`test_rfiglet.py`](test_rfiglet.py))
- **Rust implementation:** [`rust/src/main.rs`](rust/src/main.rs) (1,098 lines including embedded unit tests, Rust 2021 `std` only; manifest in [`rust/Cargo.toml`](rust/Cargo.toml))

Both programs implement the exact same CLI surface (`-f`, `-d`, `-p`, `-c`, `-o`, `-r`, `-w`, `-a`, `--bold`, `--color-mode`, `--list-fonts`, `--preview`, stdin piping, and `--` end-of-options handling) and produce matching rainbow ANSI output.

---

## High-Level Comparison

| Dimension | Python (`rfiglet.py`) | Rust (`rust/src/main.rs`) |
| --- | --- | --- |
| **Dependencies** | Zero (stdlib only) | Zero (`std` only) |
| **Code Size (excl. tests)** | ~412 lines | ~875 lines |
| **Typing Strategy** | Runtime types + optional PEP 484 annotations; stringly-typed options | Compile-time algebraic data types (`enum`, `struct`) with `FromStr` parsing |
| **Error Handling** | Custom exception (`FigletError(RuntimeError)`) caught at top level | Tagged `enum FigletError` returned via `Result<T, E>` and propagated with `?` |
| **CLI Parsing** | Declarative `argparse.ArgumentParser` built into stdlib | Explicit hand-written parser (`parse_args`) returning `Result<ParseOutcome, String>` |
| **HSV → RGB Math** | `colorsys.hsv_to_rgb` from stdlib | Explicit 6-sector HSV algorithm + `f64::rem_euclid(1.0)` |
| **Terminal Width** | `shutil.get_terminal_size` (`ioctl` under the hood) | `IsTerminal` + `COLUMNS` env var + `tput cols` subprocess fallback |
| **Random Offset** | `random.uniform(0.0, 360.0)` from stdlib | `/dev/urandom` 64-bit read with SplitMix64 timestamp+PID fallback |
| **String Assembly** | Per-line `list[str]` joined with `"".join(...)` | Single preallocated `String::with_capacity(...)` mutated in place |
| **Testing** | Separate `test_rfiglet.py` using `unittest`, `mock`, and `re` | Built-in `#[cfg(test)] mod tests`, pure env injection, custom ANSI scanner |

The overarching theme across every section below is **Python's batteries-included dynamism vs. Rust's lean, explicit static safety**. Where Python leans on rich standard-library modules (`argparse`, `colorsys`, `shutil`, `random`, `subprocess`) to stay concise, Rust's intentionally minimal `std` asks the author to write more plumbing by hand — while rewarding that effort with compile-time exhaustiveness, explicit failure paths, and zero-overhead execution.

---

## Section-by-Section Comparison

### 1. Domain Modeling, Constants & Type Safety

**Python** represents palettes, alignment flags, gradient directions, and color modes as plain strings backed by lookup dictionaries and tuples:

```python
PALETTES: dict[str, tuple[float, float]] = {
    "vibrant": (0.82, 1.0),
    "neon": (1.0, 1.0),
    "pastel": (0.45, 1.0),
}

ALIGN_FLAGS: dict[str, str] = {
    "left": "-l",
    "center": "-c",
    "right": "-r",
}
```

Validation happens at the CLI boundary (`choices=("diagonal", "horizontal", "vertical")`), while internal functions still accept arbitrary `str` values and must guard against invalid inputs at runtime (`raise ValueError(f"Unsupported color mode: {color_mode}")`).

**Rust** turns each finite domain into a dedicated `enum` (`Palette`, `Direction`, `Align`, `ColorMode`, `RequestedColorMode`) and bundles styling parameters into a `Copy` struct (`RainbowStyle`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    TrueColor,
    Ansi256,
    Ansi16,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestedColorMode {
    Auto,
    Explicit(ColorMode),
}
```

**Key difference:** Rust uses the type system to *make invalid states unrepresentable*. Separating `RequestedColorMode` (which allows `Auto`) from `ColorMode` (which does not) proves at compile time that `"auto"` can never leak into `ansi_prefix()` or `colorize_rainbow()`. Every `match` on an enum is exhaustively checked by the compiler, eliminating defensive `ValueError` branches entirely.

---

### 2. Error Handling

**Python** defines a lightweight exception subclass and relies on stack unwinding to centralize error formatting in `main()`:

```python
class FigletError(RuntimeError):
    """Raised when FIGlet is unavailable or fails to render."""
```

Any helper (`find_figlet`, `render_figlet`) raises `FigletError(message)`, and `main()` catches it in a single `try ... except FigletError as exc:` block.

**Rust** models failure explicitly in function return types using a structured `FigletError` enum implementing `Display`, `std::error::Error`, and `From<io::Error>`:

```rust
#[derive(Debug)]
enum FigletError {
    NotFound,
    Io(io::Error),
    CommandFailed(String),
}
```

**Key difference:** In Python, a caller cannot tell from a function's signature alone which exceptions it might raise. In Rust, `fn render_figlet(...) -> Result<String, FigletError>` forces every caller to acknowledge failure, while the `?` operator combined with `From<io::Error>` preserves ergonomic propagation without hidden control flow.

---

### 3. Locating & Invoking the `figlet` Binary

**Python** gets binary discovery and full stdin/stdout/stderr subprocess management in a few lines thanks to `shutil.which` and `subprocess.run`:

```python
binary = shutil.which("figlet")
result = subprocess.run(
    cmd,
    input=text,
    capture_output=True,
    text=True,
    check=False,
)
```

**Rust** has no `which` helper in `std`, so `find_figlet()` walks `env::split_paths(&path_var)` and checks both `is_file()` and — conditionally compiled with `#[cfg(unix)]` — the POSIX executable permission bits (`mode() & 0o111 != 0`).

For invoking `figlet` with piped stdin, Rust's `std::process::Command::output()` does not accept an `input` buffer directly, so `render_figlet()` spawns the child manually:

```rust
let mut child = cmd.spawn()?;
if let Some(mut stdin) = child.stdin.take() {
    if let Err(err) = stdin.write_all(text.as_bytes()) {
        if err.kind() != io::ErrorKind::BrokenPipe {
            return Err(FigletError::Io(err));
        }
    }
    // `stdin` is dropped here, closing the pipe and signaling EOF.
}
let output = child.wait_with_output()?;
```

**Key difference:** Two subtle systems-level details surface in Rust that Python's `subprocess.run` hides inside `communicate()`:
1. **Explicit EOF via RAII:** Taking and dropping `child.stdin` inside an inner scope closes the pipe before `wait_with_output()`, preventing a deadlock where `figlet` waits forever for EOF.
2. **`BrokenPipe` handling:** If `figlet` exits immediately (e.g., on an unknown font name), writing to its stdin can fail with `EPIPE`. Ignoring `ErrorKind::BrokenPipe` lets the code proceed to `wait_with_output()` and report `figlet`'s actual `stderr` message instead of a confusing broken-pipe error.

---

### 4. Font Directory Discovery & Listing

**Python** uses `pathlib.Path.glob("*.flf")` and a generator expression inside `sorted(...)`:

```python
def list_fonts(figlet_bin: str | None = None) -> list[str]:
    font_dir = get_font_dir(figlet_bin)
    if not font_dir:
        return []
    return sorted(p.stem for p in font_dir.glob("*.flf"))
```

**Rust** has no globbing in `std`, so it reads directory entries with `fs::read_dir` and composes a lazy iterator chain:

```rust
let mut fonts: Vec<String> = entries
    .filter_map(Result::ok)
    .map(|entry| entry.path())
    .filter(|path| path.extension() == Some(OsStr::new("flf")))
    .filter_map(|path| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(String::from)
    })
    .collect();
fonts.sort();
```

**Key difference:** Rust distinguishes OS-native paths (`OsStr`, which may contain non-UTF-8 bytes on Unix) from UTF-8 `String` values. Converting `file_stem()` via `.to_str()` forces explicit handling of non-UTF-8 filenames, whereas Python handles surrogate-escaped filesystem paths transparently at the cost of occasional encoding edge cases.

---

### 5. Terminal Color Capability Detection

**Python** inspects `os.environ` directly inside `detect_color_mode()`:

```python
if os.environ.get("NO_COLOR"):
    return "none"
colorterm = os.environ.get("COLORTERM", "").lower()
```

**Rust** splits detection into a pure function `detect_color_mode_from_env(requested, no_color, colorterm, term)` and a thin `detect_color_mode()` wrapper that reads `env::var(...)`:

```rust
fn detect_color_mode(requested: RequestedColorMode) -> ColorMode {
    let no_color = env::var("NO_COLOR").ok();
    let colorterm = env::var("COLORTERM").ok();
    let term = env::var("TERM").ok();
    detect_color_mode_from_env(
        requested,
        no_color.as_deref(),
        colorterm.as_deref(),
        term.as_deref(),
    )
}
```

**Key difference:** Rust runs unit tests **in parallel on multiple threads by default**, and mutating process-wide environment variables (`std::env::set_var`) is a data race across threads (and marked `unsafe` in Rust 2024). Factoring out the pure helper makes environment detection trivial to test deterministically without global state mutation or mocking frameworks.

---

### 6. Color Math: HSV → RGB, ANSI-256 & Escape Prefixes

**Python** delegates HSV conversion to `colorsys.hsv_to_rgb` and relies on Python's mathematical modulo operator (`%`), which always yields a non-negative remainder for positive divisors:

```python
r, g, b = colorsys.hsv_to_rgb(hue % 1.0, saturation, value)
return (int(round(r * 255)), int(round(g * 255)), int(round(b * 255)))
```

**Rust** implements the standard 6-sector HSV-to-RGB formula directly (18 lines) and carefully uses `f64::rem_euclid(1.0)` rather than `%`:

```rust
let h = hue.rem_euclid(1.0);
let scaled = h * 6.0;
let sector = (scaled.floor() as u32) % 6;
let frac = scaled - scaled.floor();
```

**Key differences:**
- **Modulo semantics:** In Rust (as in C), `-0.25 % 1.0 == -0.25`, which would break negative hue offsets like `-o -60`. `rem_euclid(1.0)` matches Python's Euclidean remainder (`0.75`).
- **Return types as proofs:** Python returns `tuple[int, int, int]`, requiring unit tests to assert `0 <= channel <= 255`. Rust returns `(u8, u8, u8)`, enforcing the 8-bit channel range at the type level.
- **Rounding tie-breaking:** Python's `round()` uses round-half-to-even (banker's rounding), while Rust's `f64::round()` uses round-half-away-from-zero — a subtle 1/255 edge-case difference on exact `.5` midpoints.

---

### 7. The Rainbow Gradient Engine (`colorize_rainbow`)

Both implementations share the exact same algorithm:
1. Short-circuit if the ASCII art is empty or color mode is `none`.
2. Measure `max_width` across trimmed lines and locate the first and last non-empty rows (`row_min`, `row_span`) so leading/trailing blank rows do not compress the vertical or diagonal gradient.
3. Iterate row-by-row, character-by-character, leaving spaces uncolored and emitting an ANSI escape prefix **only when it differs from `last_prefix`** (run-length compression — vital for vertical gradients, where an entire line shares one color code).
4. Append `\x1b[0m` at the end of every colored line and preserve whether the input ended with `\n`.

**Python** builds a list of string fragments per line and joins twice (`"".join(parts)`, then `"\n".join(colored_lines)`):

```python
max_width = max((len(line.rstrip()) for line in lines), default=1) or 1
...
if prefix != last_prefix:
    parts.append(prefix)
    last_prefix = prefix
parts.append(ch)
```

**Rust** writes directly into a single preallocated `String` buffer:

```rust
let max_width = lines
    .iter()
    .map(|line| line.trim_end().chars().count())
    .max()
    .unwrap_or(1)
    .max(1);
...
let mut rendered = String::with_capacity(art.len().saturating_mul(4));
```

**Key differences:**
- **UTF-8 bytes vs. Unicode characters:** In Python, `len(line)` counts Unicode code points. In Rust, `line.len()` counts UTF-8 **bytes**, so measuring display columns requires `.chars().count()` and iterating with `line.chars().enumerate()`.
- **Memory allocation strategy:** Python avoids quadratic string concatenation by accumulating a `list[str]` and calling `"".join()`. Rust avoids intermediate vectors altogether by preallocating one contiguous UTF-8 buffer (`String::with_capacity`) and pushing `&str` slices and `char`s directly.

---

### 8. Terminal Width & Random Hue Offset

**Python** gets both capabilities directly from stdlib:

```python
if sys.stdout.isatty():
    return shutil.get_terminal_size(fallback=(80, 24)).columns
...
offset = random.uniform(0.0, 360.0) if args.random_offset else args.offset
```

**Rust** stays strictly zero-dependency (no `libc`, `terminal_size`, or `rand` crates):
- **Terminal width:** Uses `std::io::IsTerminal` (stabilized in Rust 1.70), checks the `COLUMNS` environment variable, falls back to invoking `tput cols`, and finally defaults to `80`. (In production Rust with external crates, one would typically add `terminal_size` to call `ioctl(TIOCGWINSZ)` directly without spawning `tput`.)
- **Random offset:** Reads 8 bytes from `/dev/urandom` on Unix and maps the top 53 bits uniformly into `[0.0, 360.0)`, with a portable `SystemTime` + PID SplitMix64 fallback for non-Unix systems.

**Key difference:** This section shows the steepest trade-off of keeping Rust dependency-free. Python's standard library bundles OS-level terminal ioctls and a Mersenne Twister PRNG; Rust's ecosystem intentionally puts those in crates (`rand`, `terminal_size`) so `std` stays small and stable.

---

### 9. CLI Argument Parsing & Validation

**Python** declares all 13 flags, defaults, type conversions, choice constraints, and formatted help output in ~90 lines using `argparse.ArgumentParser`. Help text, error formatting, exit code `2`, short/long option aliasing, and `--` handling come for free.

**Rust** writes an explicit `parse_args()` loop (~110 lines) plus a `HELP_TEXT` constant, parsing typed fields via each enum's `FromStr` implementation (`val.parse()?`):

```rust
let (flag, inline) = if arg.starts_with("--") {
    match arg.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (arg.as_str(), None),
    }
} else {
    (arg.as_str(), None)
};
```

**Key differences:**
- **Declarative vs. imperative:** Python's `argparse` is declarative and automatically keeps `--help` synchronized with flag definitions. In zero-dependency Rust, the parser and `HELP_TEXT` must be maintained together (with `clap` in a crate-based Rust project, derive macros restore that declarative sync).
- **Stronger numeric validation:** Rust explicitly guards against `NaN` and `±inf` via `is_finite()` on `--cycles` and `--offset` — a classic floating-point edge case (`float("nan") <= 0` evaluates to `False` in Python!).

---

### 10. Entry Point, Stdin Piping, Preview Mode & Exit Codes

**Python** uses `main(argv: Sequence[str] | None = None) -> int`, writing to `sys.stdout` and raising `SystemExit(main())` under `if __name__ == "__main__":`.

**Rust** separates three layers:
1. `main() -> ExitCode` reads `env::args().skip(1)` and delegates to `run(...)`.
2. `run(args)` handles CLI parse errors (exit code `2`) and top-level `FigletError` reporting (exit code `1`).
3. `execute(&config) -> Result<ExitCode, FigletError>` holds the application flow so `?` can propagate errors cleanly.

**Key difference:** Rust locks stdout once (`let mut out = io::stdout().lock();`) when printing font lists or previews to avoid repeated mutex locking per line, and uses `let _ = out.write_all(...)` so piping into commands like `head` does not panic on `EPIPE`.

---

### 11. Testing Strategy

**Python** puts tests in a separate file ([`test_rfiglet.py`](test_rfiglet.py)) using `unittest`, `contextlib.redirect_stdout`, `unittest.mock.patch.dict` for `NO_COLOR`, `re` for stripping/extracting ANSI escapes, and `subprocess.run` for end-to-end stdin piping tests.

**Rust** collocates unit tests right inside [`rust/src/main.rs`](rust/src/main.rs) under `#[cfg(test)] mod tests`. Because `#[cfg(test)]` code is stripped from normal builds, tests can freely access private helper functions (`hue_to_rgb`, `detect_color_mode_from_env`, `parse_args`) without exposing them as a public API. Without a regex crate in `std`, `strip_ansi` and `extract_ansi_codes` are written as 15-line `Peekable<Chars>` state machines — fast, readable, and dependency-free.

---

## Building and Running Both Versions

### Python

```bash
./rfiglet "Hello World"
./rfiglet -f slant -d horizontal --bold "Rainbow!"
python3 -m unittest discover -s . -v
```

### Rust

```bash
cd rust
cargo test
cargo build --release
./target/release/rfiglet "Hello World"
./target/release/rfiglet -f slant -d horizontal --bold "Rainbow!"
```

Or compile standalone without Cargo:

```bash
rustc --edition=2021 -O rust/src/main.rs -o rfiglet_rs
rustc --edition=2021 --test rust/src/main.rs -o rfiglet_tests && ./rfiglet_tests
```

---

## Complete Source Code

Below are the complete, verbatim source files for both implementations.

### Python Implementation (`rfiglet.py`)

```python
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
```

### Rust Manifest (`rust/Cargo.toml`)

```toml
[package]
name = "rfiglet"
version = "0.1.0"
edition = "2021"
description = "Zero-dependency Rust CLI that renders FIGlet text with smooth rainbow ANSI colors."

[[bin]]
name = "rfiglet"
path = "src/main.rs"
```

### Rust Implementation (`rust/src/main.rs`)

```rust
//! rfiglet: Render text in a FIGlet font with rainbow ANSI colors.
//!
//! A zero-dependency Rust implementation parallel to `rfiglet.py`.

use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const ANSI_16_RAINBOW: [u8; 6] = [
    91, // bright red
    93, // bright yellow
    92, // bright green
    96, // bright cyan
    94, // bright blue
    95, // bright magenta
];

const HELP_TEXT: &str = "\
usage: rfiglet [OPTIONS] [TEXT ...]

Render a string in a FIGlet font with rainbow ANSI colors.

Positional arguments:
  TEXT                    Text to render. Reads from stdin when omitted.

Options:
  -h, --help              Show this help message and exit
  -f, --font FONT         FIGlet font name or path to a .flf file (default: standard)
  -d, --direction DIR     Rainbow gradient direction: diagonal, horizontal, vertical (default: diagonal)
  -p, --palette NAME      Rainbow color palette: vibrant, neon, pastel (default: vibrant)
  -c, --cycles FLOAT      Number of full rainbow cycles across the output (default: 1.0)
  -o, --offset DEG        Starting hue offset in degrees, 0-360 (default: 0)
  -r, --random-offset     Start the rainbow at a random hue offset
  -w, --width COLS        Output width in columns (default: terminal width or 80)
  -a, --align ALIGN       Text alignment: left, center, right (default: left)
      --bold              Render characters in bold
      --color-mode MODE   ANSI color depth: auto, truecolor, 256, 16, none (default: auto)
      --list-fonts        List all installed FIGlet fonts and exit
      --preview           Preview all installed FIGlet fonts with rainbow colors

Examples:
  rfiglet 'Hello World'
  rfiglet -f slant -d horizontal --bold 'Rainbow!'
  echo 'Piped input' | rfiglet -f big --palette neon
  rfiglet --list-fonts";

// ---------------------------------------------------------------------------
// Domain types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Palette {
    Vibrant,
    Neon,
    Pastel,
}

impl Palette {
    fn sv(self) -> (f64, f64) {
        match self {
            Palette::Vibrant => (0.82, 1.0),
            Palette::Neon => (1.0, 1.0),
            Palette::Pastel => (0.45, 1.0),
        }
    }
}

impl FromStr for Palette {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "vibrant" => Ok(Palette::Vibrant),
            "neon" => Ok(Palette::Neon),
            "pastel" => Ok(Palette::Pastel),
            _ => Err(format!(
                "invalid palette '{s}' (choose from: vibrant, neon, pastel)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Diagonal,
    Horizontal,
    Vertical,
}

impl FromStr for Direction {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "diagonal" => Ok(Direction::Diagonal),
            "horizontal" => Ok(Direction::Horizontal),
            "vertical" => Ok(Direction::Vertical),
            _ => Err(format!(
                "invalid direction '{s}' (choose from: diagonal, horizontal, vertical)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

impl Align {
    fn figlet_flag(self) -> &'static str {
        match self {
            Align::Left => "-l",
            Align::Center => "-c",
            Align::Right => "-r",
        }
    }
}

impl FromStr for Align {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "left" => Ok(Align::Left),
            "center" => Ok(Align::Center),
            "right" => Ok(Align::Right),
            _ => Err(format!(
                "invalid alignment '{s}' (choose from: left, center, right)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorMode {
    TrueColor,
    Ansi256,
    Ansi16,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestedColorMode {
    Auto,
    Explicit(ColorMode),
}

impl FromStr for RequestedColorMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(RequestedColorMode::Auto),
            "truecolor" => Ok(RequestedColorMode::Explicit(ColorMode::TrueColor)),
            "256" => Ok(RequestedColorMode::Explicit(ColorMode::Ansi256)),
            "16" => Ok(RequestedColorMode::Explicit(ColorMode::Ansi16)),
            "none" => Ok(RequestedColorMode::Explicit(ColorMode::None)),
            _ => Err(format!(
                "invalid color mode '{s}' (choose from: auto, truecolor, 256, 16, none)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RainbowStyle {
    direction: Direction,
    cycles: f64,
    offset_degrees: f64,
    palette: Palette,
    color_mode: ColorMode,
    bold: bool,
}

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum FigletError {
    NotFound,
    Io(io::Error),
    CommandFailed(String),
}

impl fmt::Display for FigletError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FigletError::NotFound => write!(
                f,
                "Could not find 'figlet' on PATH. Install it (e.g. 'sudo apt install figlet') and try again."
            ),
            FigletError::Io(err) => write!(f, "I/O error invoking figlet: {err}"),
            FigletError::CommandFailed(msg) => write!(f, "{msg}"),
        }
    }
}

impl Error for FigletError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            FigletError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for FigletError {
    fn from(err: io::Error) -> Self {
        FigletError::Io(err)
    }
}

// ---------------------------------------------------------------------------
// FIGlet discovery, font listing, and rendering
// ---------------------------------------------------------------------------

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_figlet() -> Result<PathBuf, FigletError> {
    let bin_name = if cfg!(windows) { "figlet.exe" } else { "figlet" };
    let path_var = env::var_os("PATH").ok_or(FigletError::NotFound)?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin_name);
        if is_executable(&candidate) {
            return Ok(candidate);
        }
    }
    Err(FigletError::NotFound)
}

fn get_font_dir(figlet_bin: &Path) -> Option<PathBuf> {
    let output = Command::new(figlet_bin).arg("-I2").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let font_dir = PathBuf::from(raw.trim());
    if font_dir.is_dir() {
        Some(font_dir)
    } else {
        None
    }
}

fn list_fonts(figlet_bin: &Path) -> Vec<String> {
    let Some(font_dir) = get_font_dir(figlet_bin) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(font_dir) else {
        return Vec::new();
    };
    let mut fonts: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new("flf")))
        .filter_map(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(String::from)
        })
        .collect();
    fonts.sort();
    fonts
}

fn render_figlet(
    text: &str,
    font: &str,
    width: Option<usize>,
    align: Align,
    figlet_bin: &Path,
) -> Result<String, FigletError> {
    let mut cmd = Command::new(figlet_bin);
    cmd.arg("-f").arg(font).arg(align.figlet_flag());
    if let Some(w) = width {
        cmd.arg("-w").arg(w.to_string());
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(text.as_bytes()) {
            // If figlet exits early (e.g. invalid font), writing stdin may
            // hit BrokenPipe; ignore it so we report figlet's own stderr.
            if err.kind() != io::ErrorKind::BrokenPipe {
                return Err(FigletError::Io(err));
            }
        }
        // `stdin` is dropped here, closing the pipe and signaling EOF.
    }

    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let message = if stderr.is_empty() {
            match output.status.code() {
                Some(code) => format!("figlet exited with status {code}"),
                None => String::from("figlet terminated by signal"),
            }
        } else {
            stderr
        };
        return Err(FigletError::CommandFailed(message));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

// ---------------------------------------------------------------------------
// Terminal capability & color math
// ---------------------------------------------------------------------------

fn detect_color_mode_from_env(
    requested: RequestedColorMode,
    no_color: Option<&str>,
    colorterm: Option<&str>,
    term: Option<&str>,
) -> ColorMode {
    if let RequestedColorMode::Explicit(mode) = requested {
        return mode;
    }
    if no_color.is_some_and(|val| !val.is_empty()) {
        return ColorMode::None;
    }
    let colorterm = colorterm.unwrap_or("").to_ascii_lowercase();
    if matches!(colorterm.as_str(), "truecolor" | "24bit") {
        return ColorMode::TrueColor;
    }
    let term = term.unwrap_or("").to_ascii_lowercase();
    if term == "dumb" {
        return ColorMode::None;
    }
    const TRUECOLOR_TOKENS: [&str; 5] = ["truecolor", "24bit", "kitty", "alacritty", "wezterm"];
    if TRUECOLOR_TOKENS.iter().any(|token| term.contains(token)) {
        return ColorMode::TrueColor;
    }
    const MODERN_TERM_PREFIXES: [&str; 4] = ["xterm", "screen", "tmux", "rxvt"];
    if term.contains("256color")
        || MODERN_TERM_PREFIXES
            .iter()
            .any(|prefix| term.starts_with(prefix))
    {
        return ColorMode::TrueColor;
    }
    ColorMode::Ansi16
}

fn detect_color_mode(requested: RequestedColorMode) -> ColorMode {
    let no_color = env::var("NO_COLOR").ok();
    let colorterm = env::var("COLORTERM").ok();
    let term = env::var("TERM").ok();
    detect_color_mode_from_env(
        requested,
        no_color.as_deref(),
        colorterm.as_deref(),
        term.as_deref(),
    )
}

fn hue_to_rgb(hue: f64, palette: Palette) -> (u8, u8, u8) {
    let (s, v) = palette.sv();
    let h = hue.rem_euclid(1.0);
    let scaled = h * 6.0;
    let sector = (scaled.floor() as u32) % 6;
    let frac = scaled - scaled.floor();

    let p = v * (1.0 - s);
    let q = v * (1.0 - s * frac);
    let t = v * (1.0 - s * (1.0 - frac));

    let (r, g, b) = match sector {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    (
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    let r6 = ((f64::from(r) / 255.0) * 5.0).round() as u8;
    let g6 = ((f64::from(g) / 255.0) * 5.0).round() as u8;
    let b6 = ((f64::from(b) / 255.0) * 5.0).round() as u8;
    16 + 36 * r6 + 6 * g6 + b6
}

fn ansi_prefix(hue: f64, color_mode: ColorMode, palette: Palette, bold: bool) -> String {
    let bold_code = if bold { "\x1b[1m" } else { "" };
    match color_mode {
        ColorMode::None => String::new(),
        ColorMode::TrueColor => {
            let (r, g, b) = hue_to_rgb(hue, palette);
            format!("{bold_code}\x1b[38;2;{r};{g};{b}m")
        }
        ColorMode::Ansi256 => {
            let (r, g, b) = hue_to_rgb(hue, palette);
            let idx = rgb_to_ansi256(r, g, b);
            format!("{bold_code}\x1b[38;5;{idx}m")
        }
        ColorMode::Ansi16 => {
            let idx = ((hue.rem_euclid(1.0) * ANSI_16_RAINBOW.len() as f64) as usize)
                % ANSI_16_RAINBOW.len();
            format!("{bold_code}\x1b[{}m", ANSI_16_RAINBOW[idx])
        }
    }
}

// ---------------------------------------------------------------------------
// Rainbow gradient engine
// ---------------------------------------------------------------------------

fn colorize_rainbow(art: &str, style: &RainbowStyle) -> String {
    if art.is_empty() || style.color_mode == ColorMode::None {
        return art.to_string();
    }

    let has_trailing_newline = art.ends_with('\n');
    let lines: Vec<&str> = art.lines().collect();
    if lines.is_empty() {
        return art.to_string();
    }

    let height = lines.len();
    let max_width = lines
        .iter()
        .map(|line| line.trim_end().chars().count())
        .max()
        .unwrap_or(1)
        .max(1);

    let mut first_non_empty: Option<usize> = None;
    let mut last_non_empty: usize = 0;
    for (idx, line) in lines.iter().enumerate() {
        if !line.trim().is_empty() {
            if first_non_empty.is_none() {
                first_non_empty = Some(idx);
            }
            last_non_empty = idx;
        }
    }

    let (row_min, row_span) = match first_non_empty {
        Some(first) => (first, last_non_empty - first + 1),
        None => (0, height),
    };

    let diag_span = (max_width + row_span * 2).max(1);
    let offset = style.offset_degrees.rem_euclid(360.0) / 360.0;

    // Preallocate generously to reduce reallocations while inserting ANSI escapes.
    let mut rendered = String::with_capacity(art.len().saturating_mul(4));

    for (row, line) in lines.iter().enumerate() {
        if row > 0 {
            rendered.push('\n');
        }
        if line.trim().is_empty() {
            rendered.push_str(line);
            continue;
        }

        let rel_row = row - row_min;
        let mut last_prefix: Option<String> = None;

        for (col, ch) in line.chars().enumerate() {
            if ch == ' ' {
                rendered.push(ch);
                continue;
            }

            let progress = match style.direction {
                Direction::Horizontal => col as f64 / max_width as f64,
                Direction::Vertical => rel_row as f64 / row_span.max(1) as f64,
                Direction::Diagonal => (col + rel_row * 2) as f64 / diag_span as f64,
            };

            let hue = (progress * style.cycles + offset).rem_euclid(1.0);
            let prefix = ansi_prefix(hue, style.color_mode, style.palette, style.bold);
            if last_prefix.as_deref() != Some(prefix.as_str()) {
                rendered.push_str(&prefix);
                last_prefix = Some(prefix);
            }
            rendered.push(ch);
        }

        if last_prefix.is_some() {
            rendered.push_str("\x1b[0m");
        }
    }

    if has_trailing_newline {
        rendered.push('\n');
    }
    rendered
}

// ---------------------------------------------------------------------------
// Terminal width & random hue offset
// ---------------------------------------------------------------------------

fn resolve_width(explicit_width: Option<usize>) -> usize {
    if let Some(w) = explicit_width {
        return w;
    }
    if !io::stdout().is_terminal() {
        return 80;
    }
    if let Ok(cols) = env::var("COLUMNS") {
        if let Ok(parsed) = cols.trim().parse::<usize>() {
            if parsed > 0 {
                return parsed;
            }
        }
    }
    if let Ok(output) = Command::new("tput").arg("cols").output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Ok(parsed) = text.trim().parse::<usize>() {
                if parsed > 0 {
                    return parsed;
                }
            }
        }
    }
    80
}

fn read_urandom_u64() -> Option<u64> {
    let mut file = fs::File::open("/dev/urandom").ok()?;
    let mut buf = [0u8; 8];
    file.read_exact(&mut buf).ok()?;
    Some(u64::from_le_bytes(buf))
}

fn fallback_seed_u64() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = nanos ^ (u64::from(std::process::id()) << 32);
    // SplitMix64 finalizer mixes low-entropy timestamp and PID bits.
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn random_hue_offset() -> f64 {
    let bits = read_urandom_u64().unwrap_or_else(fallback_seed_u64);
    let unit = (bits >> 11) as f64 / ((1u64 << 53) as f64);
    unit * 360.0
}

// ---------------------------------------------------------------------------
// CLI argument parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Config {
    text: Vec<String>,
    font: String,
    direction: Direction,
    palette: Palette,
    cycles: f64,
    offset: f64,
    random_offset: bool,
    width: Option<usize>,
    align: Align,
    bold: bool,
    color_mode: RequestedColorMode,
    list_fonts: bool,
    preview: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            text: Vec::new(),
            font: String::from("standard"),
            direction: Direction::Diagonal,
            palette: Palette::Vibrant,
            cycles: 1.0,
            offset: 0.0,
            random_offset: false,
            width: None,
            align: Align::Left,
            bold: false,
            color_mode: RequestedColorMode::Auto,
            list_fonts: false,
            preview: false,
        }
    }
}

#[derive(Debug, PartialEq)]
enum ParseOutcome {
    Help,
    Run(Config),
}

fn next_value<I>(flag: &str, inline: Option<&str>, iter: &mut I) -> Result<String, String>
where
    I: Iterator<Item = String>,
{
    if let Some(val) = inline {
        return Ok(val.to_string());
    }
    iter.next()
        .ok_or_else(|| format!("argument {flag}: expected one value"))
}

fn parse_args<I, S>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut config = Config::default();
    let mut iter = args.into_iter().map(Into::into);
    let mut positional_only = false;

    while let Some(arg) = iter.next() {
        if positional_only || !arg.starts_with('-') || arg == "-" {
            config.text.push(arg);
            continue;
        }
        if arg == "--" {
            positional_only = true;
            continue;
        }

        // Split `--flag=value` forms while leaving short flags intact.
        let (flag, inline) = if arg.starts_with("--") {
            match arg.split_once('=') {
                Some((k, v)) => (k, Some(v)),
                None => (arg.as_str(), None),
            }
        } else {
            (arg.as_str(), None)
        };

        match flag {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "-f" | "--font" => {
                config.font = next_value(flag, inline, &mut iter)?;
            }
            "-d" | "--direction" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.direction = val.parse()?;
            }
            "-p" | "--palette" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.palette = val.parse()?;
            }
            "-c" | "--cycles" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.cycles = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid float value for {flag}: '{val}'"))?;
            }
            "-o" | "--offset" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.offset = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid float value for {flag}: '{val}'"))?;
            }
            "-r" | "--random-offset" => {
                if inline.is_some() {
                    return Err(format!("flag {flag} does not take a value"));
                }
                config.random_offset = true;
            }
            "-w" | "--width" => {
                let val = next_value(flag, inline, &mut iter)?;
                let parsed = val
                    .parse::<isize>()
                    .map_err(|_| format!("invalid integer value for {flag}: '{val}'"))?;
                if parsed < 1 {
                    return Err(String::from("--width must be a positive integer"));
                }
                config.width = Some(parsed as usize);
            }
            "-a" | "--align" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.align = val.parse()?;
            }
            "--bold" => {
                if inline.is_some() {
                    return Err(format!("flag {flag} does not take a value"));
                }
                config.bold = true;
            }
            "--color-mode" => {
                let val = next_value(flag, inline, &mut iter)?;
                config.color_mode = val.parse()?;
            }
            "--list-fonts" => {
                if inline.is_some() {
                    return Err(format!("flag {flag} does not take a value"));
                }
                config.list_fonts = true;
            }
            "--preview" => {
                if inline.is_some() {
                    return Err(format!("flag {flag} does not take a value"));
                }
                config.preview = true;
            }
            _ => {
                return Err(format!("unrecognized argument: {arg}"));
            }
        }
    }

    if !config.cycles.is_finite() || config.cycles <= 0.0 {
        return Err(String::from("--cycles must be greater than 0"));
    }
    if !config.offset.is_finite() {
        return Err(String::from("--offset must be a finite number"));
    }

    Ok(ParseOutcome::Run(config))
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn run<I, S>(args: I) -> ExitCode
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let config = match parse_args(args) {
        Ok(ParseOutcome::Help) => {
            let _ = writeln!(io::stdout(), "{HELP_TEXT}");
            return ExitCode::SUCCESS;
        }
        Ok(ParseOutcome::Run(cfg)) => cfg,
        Err(msg) => {
            eprintln!("rfiglet: error: {msg}");
            eprintln!("Try 'rfiglet --help' for more information.");
            return ExitCode::from(2);
        }
    };

    match execute(&config) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("rfiglet: {err}");
            ExitCode::FAILURE
        }
    }
}

fn execute(config: &Config) -> Result<ExitCode, FigletError> {
    let figlet_bin = find_figlet()?;

    if config.list_fonts {
        let fonts = list_fonts(&figlet_bin);
        if fonts.is_empty() {
            eprintln!("No FIGlet fonts found.");
            return Ok(ExitCode::FAILURE);
        }
        let mut out = io::stdout().lock();
        for font in fonts {
            let _ = writeln!(out, "{font}");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let color_mode = detect_color_mode(config.color_mode);
    let offset = if config.random_offset {
        random_hue_offset()
    } else {
        config.offset
    };
    let width = resolve_width(config.width);
    let style = RainbowStyle {
        direction: config.direction,
        cycles: config.cycles,
        offset_degrees: offset,
        palette: config.palette,
        color_mode,
        bold: config.bold,
    };

    if config.preview {
        let fonts = list_fonts(&figlet_bin);
        if fonts.is_empty() {
            eprintln!("No FIGlet fonts found.");
            return Ok(ExitCode::FAILURE);
        }
        let sample = if config.text.is_empty() {
            None
        } else {
            Some(config.text.join(" "))
        };
        let mut out = io::stdout().lock();
        for font in &fonts {
            let _ = writeln!(out, "=== {font} ===");
            let art = render_figlet(
                sample.as_deref().unwrap_or(font.as_str()),
                font,
                Some(width),
                config.align,
                &figlet_bin,
            )?;
            let colored = colorize_rainbow(&art, &style);
            let _ = out.write_all(colored.as_bytes());
        }
        return Ok(ExitCode::SUCCESS);
    }

    let text = if !config.text.is_empty() {
        config.text.join(" ")
    } else if !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf)?;
        buf.trim_end_matches(['\r', '\n']).to_string()
    } else {
        eprintln!("rfiglet: error: provide text as an argument or pipe it via stdin");
        eprintln!("Try 'rfiglet --help' for more information.");
        return Ok(ExitCode::from(2));
    };

    if text.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }

    let art = render_figlet(&text, &config.font, Some(width), config.align, &figlet_bin)?;
    let colored = colorize_rainbow(&art, &style);
    let mut out = io::stdout().lock();
    let _ = out.write_all(colored.as_bytes());
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run(env::args().skip(1))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn strip_ansi(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for esc in chars.by_ref() {
                    if esc == 'm' {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn extract_ansi_codes(text: &str) -> Vec<String> {
        let mut codes = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                let mut seq = String::from("\x1b");
                seq.push(chars.next().unwrap());
                for esc in chars.by_ref() {
                    seq.push(esc);
                    if esc == 'm' {
                        break;
                    }
                }
                codes.push(seq);
            }
        }
        codes
    }

    #[test]
    fn hue_zero_is_red_dominant() {
        let (r, g, b) = hue_to_rgb(0.0, Palette::Vibrant);
        assert_eq!(r, 255);
        assert!(g < 100);
        assert_eq!(g, b);
    }

    #[test]
    fn negative_and_wrapping_hues_stay_valid() {
        for palette in [Palette::Vibrant, Palette::Neon, Palette::Pastel] {
            for hue in [-0.25, 0.0, 0.16, 0.33, 0.5, 0.67, 0.83, 1.0, 1.25] {
                let _ = hue_to_rgb(hue, palette);
            }
        }
        assert_eq!(
            hue_to_rgb(-0.25, Palette::Vibrant),
            hue_to_rgb(0.75, Palette::Vibrant)
        );
    }

    #[test]
    fn rgb_to_ansi256_extremes() {
        assert_eq!(rgb_to_ansi256(0, 0, 0), 16);
        assert_eq!(rgb_to_ansi256(255, 255, 255), 231);
        assert_eq!(rgb_to_ansi256(255, 0, 0), 196);
    }

    #[test]
    fn ansi_prefix_modes() {
        assert_eq!(
            ansi_prefix(0.0, ColorMode::None, Palette::Vibrant, false),
            ""
        );
        assert!(
            ansi_prefix(0.0, ColorMode::TrueColor, Palette::Vibrant, false)
                .starts_with("\x1b[38;2;")
        );
        assert!(
            ansi_prefix(0.0, ColorMode::Ansi256, Palette::Vibrant, false).starts_with("\x1b[38;5;")
        );
        assert_eq!(
            ansi_prefix(0.0, ColorMode::Ansi16, Palette::Vibrant, false),
            "\x1b[91m"
        );
        assert!(
            ansi_prefix(0.0, ColorMode::Ansi16, Palette::Vibrant, true).starts_with("\x1b[1m\x1b[")
        );
    }

    #[test]
    fn preserves_plain_text_and_trailing_newline() {
        let sample = "  /\\\n /  \\\n/____\\\n";
        for direction in [
            Direction::Diagonal,
            Direction::Horizontal,
            Direction::Vertical,
        ] {
            for color_mode in [
                ColorMode::TrueColor,
                ColorMode::Ansi256,
                ColorMode::Ansi16,
                ColorMode::None,
            ] {
                let style = RainbowStyle {
                    direction,
                    cycles: 1.0,
                    offset_degrees: 0.0,
                    palette: Palette::Vibrant,
                    color_mode,
                    bold: false,
                };
                let colored = colorize_rainbow(sample, &style);
                assert_eq!(strip_ansi(&colored), sample);
                assert!(colored.ends_with('\n'));
            }
        }
    }

    #[test]
    fn vertical_emits_single_color_code_per_line() {
        let style = RainbowStyle {
            direction: Direction::Vertical,
            cycles: 1.0,
            offset_degrees: 0.0,
            palette: Palette::Vibrant,
            color_mode: ColorMode::TrueColor,
            bold: false,
        };
        let colored = colorize_rainbow("AAAA\nBBBB\nCCCC\n", &style);
        let lines: Vec<&str> = colored.lines().collect();
        assert_eq!(lines.len(), 3);

        let mut first_codes = HashSet::new();
        for line in lines {
            let codes = extract_ansi_codes(line);
            assert_eq!(codes.len(), 2);
            assert_eq!(codes[1], "\x1b[0m");
            first_codes.insert(codes[0].clone());
        }
        assert_eq!(first_codes.len(), 3);
    }

    #[test]
    fn horizontal_changes_color_across_columns() {
        let style = RainbowStyle {
            direction: Direction::Horizontal,
            cycles: 1.0,
            offset_degrees: 0.0,
            palette: Palette::Vibrant,
            color_mode: ColorMode::TrueColor,
            bold: false,
        };
        let colored = colorize_rainbow("ABCDEF", &style);
        let codes: Vec<String> = extract_ansi_codes(&colored)
            .into_iter()
            .filter(|c| c != "\x1b[0m")
            .collect();
        assert_eq!(codes.len(), 6);
        let unique: HashSet<&String> = codes.iter().collect();
        assert_eq!(unique.len(), 6);
    }

    #[test]
    fn no_color_env_disables_auto_color() {
        assert_eq!(
            detect_color_mode_from_env(
                RequestedColorMode::Auto,
                Some("1"),
                Some("truecolor"),
                Some("xterm-256color")
            ),
            ColorMode::None
        );
        assert_eq!(
            detect_color_mode_from_env(
                RequestedColorMode::Explicit(ColorMode::TrueColor),
                Some("1"),
                None,
                None
            ),
            ColorMode::TrueColor
        );
    }

    #[test]
    fn parse_args_handles_flags_and_leading_dash_text() {
        let outcome = parse_args([
            "-f",
            "mini",
            "--color-mode=none",
            "--bold",
            "--",
            "-hi",
        ])
        .expect("arguments should parse");

        match outcome {
            ParseOutcome::Run(cfg) => {
                assert_eq!(cfg.font, "mini");
                assert_eq!(cfg.color_mode, RequestedColorMode::Explicit(ColorMode::None));
                assert!(cfg.bold);
                assert_eq!(cfg.text, vec!["-hi"]);
            }
            ParseOutcome::Help => panic!("unexpected Help outcome"),
        }
    }

    #[test]
    fn parse_args_rejects_invalid_cycles_and_width() {
        assert!(parse_args(["-c", "0", "hi"]).is_err());
        assert!(parse_args(["-w", "0", "hi"]).is_err());
        assert!(parse_args(["-w", "-5", "hi"]).is_err());
    }
}
```
