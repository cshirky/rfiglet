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
