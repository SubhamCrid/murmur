# Hotkeys, Floating Bar & Voice Commands

## Keyboard & Mouse Controls

| Control | Action |
| :--- | :--- |
| Hold `Right Alt` | Push-to-Talk dictation (customizable in **Settings → General**). |
| Tap `Right Alt` | Hands-free toggle dictation (in Hybrid or Toggle mode). |
| Hold / Tap `Right Alt + Space` | Command Mode: rewrites selected text or generates at cursor. |
| `Esc` *(while listening)* | Cancels dictation and restores audio. |
| Floating Bar `×` / `✓` / body | Cancel (`×`), confirm (`✓`), or toggle dictation. |
| Drag Floating Bar | Snaps to `Bottom`, `Top`, `Left`, or `Right` screen edge. |
| Right-click Floating Bar | Toggle dictation, open dashboard, hide 1 hour, dock mode, pause, or quit. |
| Right-click Tray Icon | Dictation mode, bar visibility, memory policy, pause, check/restart for updates, or quit. |

---

## Spoken Formatting & Corrections (Smart Mode)

### Formatting
- `"new line"` → line break (`\n`)
- `"new paragraph"` → blank-line break (`\n\n`)
- `"bullet point"` → bullet line (`\n- `)

### Self-Corrections
- **Full reset**: `"scratch that"`, `"scratch all that"`, `"cut all that"`, `"forget all that"`, `"ignore all that"`, `"erase all that"`
- **Phrase reset (after 2+ words)**: `"cut it off"`, `"cut there"`, `"forget that"`, `"erase that"`, `"start over"`, `"never mind"`, `"nevermind"`, `"no no no"`
- **Inline pivots**: `"wait no ..."`, `"no wait ..."`, `"no actually ..."`, `"actually make it ..."`, `"cut that ..."`

### Snippets
- Say `"<cue>"` or `"insert <cue>"` to expand any enabled snippet.

---

## Instant Command Mode Transforms

When text is highlighted, these spoken instructions run deterministically in `<1 ms` (all other instructions route to the local AI model if installed):

| Spoken Instruction | Output |
| :--- | :--- |
| `"uppercase"`, `"make uppercase"`, `"all caps"`, `"make this all caps"`, `"capitalize all"` | `UPPERCASE` |
| `"lowercase"`, `"make lowercase"`, `"all lowercase"`, `"lower case"` | `lowercase` |
| `"title case"`, `"make title case"`, `"capitalize"` | `Title Case` |
| `"snake case"`, `"make snake case"`, `"to snake case"` | `snake_case` |
| `"camel case"`, `"make camel case"`, `"to camel case"` | `camelCase` |
| `"sort lines"`, `"alphabetize"`, `"sort alphabetically"` | Alphabetically sorted lines |
| `"bullet list"`, `"make this a bullet list"`, `"bullet this"`, `"turn into bullets"` | Markdown `- ` list |
| `"trim whitespace"`, `"clean whitespace"` | Collapsed whitespace |
