# Hotkeys, Floating Bar & Voice Commands

## 1. Keyboard & Mouse Controls

| Control | Action |
| :--- | :--- |
| **Hold `Right Alt`** *(default Dictation hotkey)* | Push-to-Talk: records while held, transcribes and pastes on release. |
| **Tap `Right Alt`** *(Hybrid / Toggle mode)* | Hands-free toggle: tap once to start dictating, tap again to stop and paste. |
| **Hold / Tap `Right Alt + Space`** *(default Command hotkey)* | Command Mode: rewrites currently highlighted text according to your spoken instruction, or generates text at the cursor if nothing is selected. |
| **`Esc`** *(while listening)* | Cancels active dictation cleanly and restores system media audio. |
| **Click `×` / `✓` on Floating Bar** | Cancels (`×`) or confirms (`✓`) active dictation directly. |
| **Click Floating Bar body** | Starts or stops dictation without pressing the hotkey. |
| **Drag Floating Bar** | Snaps the bar to the `Bottom`, `Top`, `Left`, or `Right` screen edge. |
| **Right-click Floating Bar** | Opens quick menu: Start/Stop Dictation, Open Murmur, Hide for 1 hour, Bar visibility (`Only show while dictating` / `Dock at screen edge`), Pause Hotkey, and Quit Murmur. |
| **Right-click Tray Icon** | Quick controls for Dictation Mode (`Smart` / `Raw`), Floating Bar visibility, Memory Policy (`Hybrid` / `Ultra-Low RAM` / `Always Warm`), Pause Hotkey, `Check for Updates...` / `Restart to Update`, and Quit Murmur. |

*(All hotkeys and trigger modes—Push-to-Talk, Toggle, or Hybrid—are customizable in **Settings → General**.)*

---

## 2. Spoken Voice Commands (Dictation Cleanup)

Implemented in `crates/flow-core/src/refiner.rs` (active in **Smart Mode**, disabled in **Raw Mode**).

### Spoken Formatting
| Spoken Phrase | Output |
| :--- | :--- |
| `"new line"` | Inserts a line break (`\n`) |
| `"new paragraph"` | Inserts a blank-line break (`\n\n`) |
| `"bullet point"` | Starts a bulleted line (`\n- `) |

### Spoken Self-Corrections
| Spoken Phrase | Behavior |
| :--- | :--- |
| `"scratch that"`, `"scratch all that"`, `"cut all that"`, `"forget all that"`, `"ignore all that"`, `"erase all that"` | Discards preceding speech in the current utterance and keeps what follows. |
| `"cut it off"`, `"cut there"`, `"forget that"`, `"erase that"`, `"start over"`, `"never mind"`, `"nevermind"`, `"no no no"` | Discards preceding speech when at least 2 words precede the cue. |
| `"wait no ..."`, `"no wait ..."`, `"no actually ..."`, `"actually make it ..."`, `"cut that ..."` | Resolves mid-sentence corrections inline (or semantically when Local AI refiner is active). |

### Snippet Expansion
| Spoken Phrase | Behavior |
| :--- | :--- |
| `"<cue>"` or `"insert <cue>"` | Expands any enabled saved snippet matching `<cue>` directly into its replacement text. |

---

## 3. Instant Deterministic Command Mode Transforms

When text is highlighted and you invoke **Command Mode** (`Right Alt + Space`), these instructions execute deterministically in `<1 ms` with zero LLM overhead (any other instruction routes to the local LFM2.5 AI model if installed):

| Spoken Command | Transform |
| :--- | :--- |
| `"uppercase"`, `"make uppercase"`, `"all caps"`, `"make this all caps"`, `"capitalize all"` | Converts selected text to `UPPERCASE`. |
| `"lowercase"`, `"make lowercase"`, `"all lowercase"`, `"lower case"` | Converts selected text to `lowercase`. |
| `"title case"`, `"make title case"`, `"capitalize"` | Converts selected text to `Title Case`. |
| `"snake case"`, `"make snake case"`, `"to snake case"` | Converts selected text or identifier to `snake_case`. |
| `"camel case"`, `"make camel case"`, `"to camel case"` | Converts selected text or identifier to `camelCase`. |
| `"sort lines"`, `"alphabetize"`, `"sort alphabetically"` | Sorts non-empty lines alphabetically (case-insensitive). |
| `"bullet list"`, `"make this a bullet list"`, `"bullet this"`, `"turn into bullets"` | Formats lines (or comma/semicolon-separated items) into a `- ...` Markdown bullet list. |
| `"trim whitespace"`, `"clean whitespace"` | Collapses extra whitespace cleanly. |
