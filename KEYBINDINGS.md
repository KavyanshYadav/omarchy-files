# Files keyboard shortcuts

Open **Settings → Keyboard** to remap the primary shortcuts listed there. Changes apply immediately. Shortcuts below are defaults.

Vim keys apply while the file view has focus. Text fields and the command palette accept normal text editing. Press Escape to dismiss the active popup or leave search.

From the dashboard, `g` opens locations, `t` opens tabs, `x` opens the synced terminal, `X` opens a terminal tab, and `s` or `f` opens folder search. Ctrl+P opens the command palette.

| Task | Vim-style key | Other key |
|---|---|---|
| Move the selection | `h` / `j` / `k` / `l` | Arrow keys |
| Go to the parent folder | `i` | Alt+Up |
| Open the selected item | `o` | Enter |
| Open a file with its default app | | Ctrl+Enter |
| Jump to first / last item | `G` for last | Home / End |
| Move by half a page | Ctrl+U / Ctrl+D | PageUp / PageDown |
| Open places, saved folders, and recent folders | `g` | |
| Quick Look | | Space |
| Filter the current folder | `s` / `/` | Ctrl+Alt+F |
| Search filenames recursively | `f` | Ctrl+F |
| Search file contents recursively | | Ctrl+Shift+F |
| Fuzzy search filenames in the current folder | | Ctrl+Shift+P |
| Go back / forward | `H` / `L` | Alt+Left / Alt+Right |
| Copy / paste a file inside Files | `yy` / `p` | Ctrl+C / Ctrl+V |
| Copy absolute path to the system clipboard | | Ctrl+Shift+C |
| Rename | `r` | F2 |
| Create folder | | Ctrl+Shift+N |
| Confirm a move to Trash | `dd` | Delete |
| Extract selected archive | | Ctrl+E |
| Switch between grid and details | | Ctrl+Alt+1 |
| Open the command palette | | Ctrl+P or F1 |
| Move up / down in palettes and menus | Shift+K / Shift+J | Up / Down |
| Open Settings | | Ctrl+, |
| Cycle Settings sections | | Ctrl+PageUp / Ctrl+PageDown |
| Show keyboard shortcuts | `?` | |
| Select all items in the current view | | Ctrl+A |
| Extend selection | Shift+J / Shift+K | Shift+Arrow |
| Open actions for the selection | `e` / `E` | Shift+F10 |
| New / close / reopen tab | | Ctrl+T / Ctrl+W / Ctrl+Shift+T |
| Jump directly to tab 1–9 | | Ctrl+1–9 |
| Open the tab switcher | `t` | |
| Next / previous tab | | Ctrl+L / Ctrl+H |
| Toggle the synced terminal | `x` | Ctrl + backtick |
| Open a standalone terminal tab | `X` | Ctrl + Shift + backtick |
| Switch focus between Files and a synced terminal | | Ctrl+Tab or Ctrl+Shift+F6 |
| Close the active tab from an embedded terminal | | Ctrl + Shift + W |

With a synced terminal visible, Ctrl+Tab switches panes. Use Ctrl+1–9 to jump directly to a tab. Alt+Tab and Alt+Shift+Tab also cycle tabs when the desktop forwards the keystroke. Hyprland can reserve them for window switching.

The command palette is searchable by name and related terms. Try `unzip`, `checksum`, `open with`, `new file`, or `containing folder`. Right-click a file or folder for actions on that item. Right-click the folder heading for actions on the current location.

## List view

Click **Name**, **Type**, **Size**, or **Modified** to sort. Click the same heading again to reverse the direction. Drag the divider before a column to resize it. The gear beside the headings lets you hide, show, or reset columns. The command palette also offers **Sort folder** and **Configure list columns**.

## Mouse selection and transfers

Drag from empty space in the file view to draw a selection rectangle. Ctrl-click adds or removes an item. Shift-click selects a range. Hold Ctrl while drawing a rectangle to add its items to the current selection.

Drag selected items onto a folder, a folder tab, or a place in the sidebar. Hover on a tab to switch to it while dragging, then drop into its folder or a subfolder. Same-filesystem drops move by default. Hold Ctrl to copy. Drops from external apps and cross-filesystem drops copy.

Drop files into a terminal pane or terminal tab to paste shell-quoted paths relative to its working directory. Hold Alt for absolute paths. Drop files onto a Neovim pane or tab to open them in that session.

## Follow-up keymap ideas

- A keymap file could support user overrides, including conflicts with desktop shortcuts and distinct bindings for navigation and text entry.
- Bookmarks could use Vim-style marks to store and jump to named locations.
- Batch rename, conversion presets, and job cancellation fit the same palette once those interfaces exist.

## Terminals

Use the command palette to open the desktop’s default terminal in the current folder, create an independent terminal tab, or open a synced terminal below or beside the file view. Drag the divider to resize the embedded pane. The sidebar’s **Terminals** list focuses open terminals. Use the top tab bar to switch between file tabs.

Embedded terminals use your login shell. Two-way directory sync is available for Bash. If the shell is running a command or has unfinished input, Files waits for a prompt before applying a new folder. Use Ctrl+Shift+V to paste and Ctrl+Shift+C to copy the visible terminal screen.

## Media viewers

Select a video and open **Quick Look** to preview it paused. Use the seek bar or choose **Open in tab** for a larger player. In a video tab, Space toggles playback and Left / Right seek by five seconds.

Use **Open image viewer** on an image or folder. Left / Right (or `h` / `l`) change the image, Home / End jump to the first or last, Backspace opens the parent folder, and Alt+Left goes back. Use `g` to find a subfolder and `f` to toggle the folder list.


## Neovim

Use **Edit in Neovim on the right** or **Edit in a Neovim tab** from the command palette or a file's context menu. Files runs the installed `nvim` and inherits its usual configuration. Opening a text-search result starts at the matching line.

Use Ctrl+Shift+F7 to switch between Files and a Neovim pane. Ctrl+Tab also switches between them when the synced terminal is closed. The pane can be resized and moved into a full tab with its open buffers. Use Ctrl+Shift+W or the editor's close button to request a normal quit. Use `:wqa` to save and quit or `:qa!` to discard changes.

## Download manager

Use **Download manager** in the sidebar or **Download link here** in the command palette. Paste one link per line, choose a destination, and press Ctrl+Enter to submit. Put mirrors for the same file on one line separated by `|`. You can enter an expected SHA-256 for a single download. Hydra keeps active downloads running in the background when Files closes. Tab moves between the form and queue controls. **Reveal in Files** opens the containing folder and selects the completed output.

Hover over an image entry to see a floating preview. Move away to dismiss it or use Space to open Quick Look.
