# rfiglet

A zero-dependency Python 3 command-line utility that renders text in any installed FIGlet font with smooth rainbow ANSI colors.

## Usage

```bash
./rfiglet "Hello World"
./rfiglet -f slant -d horizontal --bold "Rainbow!"
echo "Piped text" | ./rfiglet -f big --palette neon
./rfiglet --list-fonts
./rfiglet --preview "Hi"
```

### Options

| Flag | Description | Default |
| --- | --- | --- |
| `-f, --font FONT` | FIGlet font name or `.flf` path | `standard` |
| `-d, --direction DIR` | Gradient direction: `diagonal`, `horizontal`, `vertical` | `diagonal` |
| `-p, --palette NAME` | Color palette: `vibrant`, `neon`, `pastel` | `vibrant` |
| `-c, --cycles FLOAT` | Number of full rainbow cycles across the text | `1.0` |
| `-o, --offset DEG` | Starting hue offset in degrees (`0`-`360`) | `0` |
| `-r, --random-offset` | Start at a random hue | off |
| `-w, --width COLS` | Max output width in columns | terminal width (or `80`) |
| `-a, --align ALIGN` | Alignment: `left`, `center`, `right` | `left` |
| `--bold` | Render in bold | off |
| `--color-mode MODE` | `auto`, `truecolor`, `256`, `16`, or `none` | `auto` |
| `--list-fonts` | List available FIGlet fonts | — |
| `--preview` | Preview all installed fonts with rainbow colors | — |

## Optional: Add to `PATH`

```bash
ln -s /home/cshirky/ai_projects/figlet/rfiglet ~/.local/bin/rfiglet
```

## Tests

```bash
python3 -m unittest discover -s /home/cshirky/ai_projects/figlet -v
```
