# Files keyboard shortcuts

Vim keys apply while the file view has focus. Text fields and the command palette accept normal text editing. Press Escape to dismiss the active popup or leave search.

| Task | Vim-style key | Other key |
|---|---|---|
| Move the selection | `h` / `j` / `k` / `l` | Arrow keys |
| Go to the parent folder | `i` | Alt+Up |
| Open the selected item | `o` | Enter |
| Open a file with its default app | | Ctrl+Enter |
| Jump to first / last item | `gg` / `G` | Home / End |
| Move by half a page | Ctrl+U / Ctrl+D | PageUp / PageDown |
| Go to Home / Downloads | `gh` / `gd` | |
| Quick Look | | Space |
| Filter the current folder | `s` / `/` | Ctrl+Alt+F |
| Search filenames recursively | `f` | Ctrl+F |
| Search file contents recursively | | Ctrl+Shift+F |
| Fuzzy search filenames in the current folder | | Ctrl+Shift+P |
| Edit the folder path | | Ctrl+L |
| Go back / forward | `H` / `L` | Alt+Left / Alt+Right |
| Copy / paste a file inside Files | `yy` / `p` | Ctrl+C / Ctrl+V |
| Copy absolute path to the system clipboard | | Ctrl+Shift+C |
| Rename | `r` | F2 |
| Create folder | | Ctrl+Shift+N |
| Confirm a move to Trash | `dd` | Delete |
| Extract selected archive | | Ctrl+E |
| Switch between grid and details | | Ctrl+Alt+1 |
| Open the command palette | | Ctrl+P or F1 |
| Show keyboard shortcuts | `?` | |
| Select all items in the current view | | Ctrl+A |
| Extend selection | Shift+J / Shift+K | Shift+Arrow |
| Open actions for the selection | `e` / `E` | Shift+F10 |
| New / close / reopen tab | | Ctrl+T / Ctrl+W / Ctrl+Shift+T |
| Jump directly to tab 1–9 | | Ctrl+1–9 |
| Next / previous tab | | Ctrl+Tab / Ctrl+Shift+Tab |

Alt+Tab and Alt+Shift+Tab also cycle tabs when the desktop forwards the keystroke. Hyprland can reserve them for window switching.

The command palette is searchable by name and related terms. Try `unzip`, `checksum`, `open with`, `new file`, or `containing folder`. Right-click a file or folder for actions on that item. Right-click the folder heading for actions on the current location.

## Mouse selection and transfers

Drag from empty space in the file view to draw a selection rectangle. Ctrl-click adds or removes an item. Shift-click selects a range. Hold Ctrl while drawing a rectangle to add its items to the current selection.

Drag a selected group onto a folder, a tab, or a place in the sidebar. A drop within the same filesystem moves the files. Hold Ctrl to copy them instead. Drops received from other apps and drops across filesystems use copy. Transfers preserve existing files with the same name.

## Follow-up keymap ideas

- A keymap file could support user overrides, including conflicts with desktop shortcuts and distinct bindings for navigation and text entry.
- Bookmarks could use Vim-style marks to store and jump to named locations.
- Batch rename, conversion presets, and job cancellation fit the same palette once those interfaces exist.
