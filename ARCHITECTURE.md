# Linux file manager architecture

The application is a local-first Linux file manager for keyboard and mouse. Its first complete workflow is to find an archive in Downloads, inspect it, extract selected files, convert and rename them in bulk, and move the outputs into a project. The Rust application layer owns this workflow. GPUI and GPUI Kit will render its state and dispatch its commands. Linux with Wayland is the first platform, with Omarchy and Hyprland as the initial desktop integration targets.

## Process and module boundaries

Start with one application process and separate subprocesses for tools and isolated extensions. Keep the current Cargo package and split responsibilities into modules as they gain real callers. The headless CLI and the eventual GUI both use the same application commands.

```mermaid
flowchart TD
    UI[GPUI desktop shell] --> APP[Application controller]
    CLI[Headless CLI and benchmarks] --> APP
    APP --> SESSION[Tabs, selection and session store]
    APP --> LOC[Location providers]
    APP --> FIND[Search and previews]
    APP --> JOB[Operation scheduler]
    APP --> REG[Capability registry]
    LOC --> LOCAL[Local filesystem]
    LOC --> ADAPTER[Built-in adapters and extension host]
    FIND --> LOCAL
    FIND --> ADAPTER
    JOB --> LOCAL
    JOB --> ADAPTER
    REG --> ADAPTER
```

| Boundary | Owns |
|---|---|
| **Application controller** | Commands, tab and pane state, selection, request generations, and the events observed by clients. The controller is the single writer of session state. |
| **Locations and filesystem** | Directory snapshots, lazy metadata, change notifications, path and entry identities, and local file operations. Archive locations implement a read-only provider. |
| **Search and previews** | Cancellable searches and previews, ranking, streamed results, and bounded caches. Existing search workers remain independent of directory navigation. |
| **Operations** | Planning and running mutations, scheduling, conflict decisions, progress, recovery records, and outputs. Jobs belong to the session and can outlive a closed tab. |
| **Capabilities and adapters** | Discoverable commands, previewers, location providers, tool availability, capability validation, and subprocess lifecycle. |
| **Desktop shell** | Rendering, input and focus, dialogs, clipboard, drag-and-drop, and compositor integration. A keyboard binding, context menu item, and toolbar action dispatch the same command. |

## State, locations, and commands

A session has windows. Each window has tabs, and each tab has one pane or two independent panes in split view. Each pane owns its location, history, sort, focus, and selection. Persist open and pinned tabs, locations, history, and view preferences. Restore locations independently so an unavailable drive or archive leaves a recoverable tab. Load the active location first and restore other snapshots when selected.

A location is a typed reference with a provider and its native address. A local address stores a lossless Unix path. An archive address stores the outer archive reference and the entry path within the archive. Give each provider explicit capabilities such as list, read, watch, and write. Search results carry their original location and entry reference so a result can be opened or selected in its source and used in an operation.

Use entry references scoped to their provider and location rather than list indices. Keep display text separate from native path bytes. Reconcile selection across refreshes when identity can be established, and revalidate an operation's inputs if their identity or relevant metadata changed after planning.

The application accepts typed commands such as `OpenLocation`, `StartSearch`, `PlanOperation`, `ResolveConflict`, and `CancelJob`. Commands that start work return a request or job ID. Workers publish snapshots, result batches, outcomes, and progress. A pane scopes transient results by its current request generation. When a user changes location, search, or preview, the controller cancels obsolete work and ignores any late results for that generation. Bound result queues, coalesce progress updates, and preserve completion and error events.

## Browsing, search, and previews

Use the existing names-and-types scan and request extra metadata when a visible column, sort mode, or operation requires it. An early batch may arrive in filesystem order. The controller preserves selection by entry identity when the sorted snapshot arrives. Cache recently visited folders by estimated memory cost. Watch open local directories, coalesce changes, and rescan after watcher overflow or an uncertain rename.

Keep the four existing search paths. Folder filtering and fuzzy ranking run on the open snapshot. Live filename and content search stream from `fd` and `ripgrep` through dedicated workers. Query scope, hidden files, ignore rules, and literal versus regex matching are explicit options. A future filename or document index serves chosen roots, reports freshness, and leaves live search available for unindexed paths. Validate cached hits before file operations.

Preview providers return host-renderable content such as text, an image, a PDF page, or media metadata. Prioritize the selected entry, then nearby thumbnails. Cancel prefetch on navigation and invalidate cached previews when the source or renderer version changes. Decode complex formats in helpers and put limits on the bytes and dimensions accepted by the host.

## File operations and recovery

Copy, move, trash, batch rename, extraction, and conversion share a plan-and-run contract. A plan captures the selected inputs, requested transformations, proposed outputs, and conflict policy. Resolve collisions before committing each output and recheck them at publication time. Bulk rename checks duplicate targets and rename cycles. Conversion defaults to keeping originals and uses a designated output directory.

Jobs move through queued, running, waiting for input, and terminal states. Terminal results distinguish success, partial success, cancellation, failure, and interruption by process exit. Report progress per item and per byte when the backend can measure it. Users can review or retry failed items using a fresh plan. Cancelling stops pending work and cleans up staged files. Already committed outputs stay visible in the result.

Give navigation its own worker capacity. Keep transfers, live searches, and CPU-heavy conversions on bounded queues with distinct concurrency limits. A converter waiting for a conflict decision releases its execution slot. Revalidate the operation before it resumes.

Stage new files on the destination filesystem before publishing them. Use a no-replace commit for conflict-sensitive writes. Use a filesystem rename for a same-mount move where available. For a cross-filesystem move, complete and publish the destination before deleting the source. Use a job-owned staging directory for extraction, contain all paths inside the selected destination, and apply limits for archive size and entry count. Record what was committed and where before reporting completion.

Persist job summaries and output checkpoints for interrupted work. On restart, inspect interrupted jobs and offer recovery with fresh validation. Treat an interruption between filesystem publication and a journal update as uncertain and inspect both source and destination. Offer undo only for operations with a verified inverse, such as an eligible Trash restore or rename.

When the user selects photos inside an archive and chooses Extract, the controller passes the archive entry references to the planner. The archive adapter writes the selected files to staging. After the scheduler publishes them, the completed job supplies local entry references. The user can select those outputs for Convert or Rename through the same command interface.

## Adapters and plugins

Build the first adapters against three extension interfaces. A **command** accepts a selection and typed parameters, then proposes an operation. A **previewer** reads a selected file and returns a preview. A **location provider** lists or reads a location such as an archive. A manifest declares interface version, capabilities, supported formats, and required tools. Load the implementation when the user invokes it or requests a supported preview. Report missing tools in the application with the operations they enable.

Use libarchive or bsdtar as the first archive adapter and evaluate 7-Zip for formats or encryption cases it handles better. Use ImageMagick for image conversions, FFmpeg for media, LibreOffice for Office-to-PDF, and Pandoc for document-format conversions. Keep a format matrix for list, extract, create, and encrypted archives, and probe installed conversion formats. Pass typed arguments directly to tools. The host supervises subprocesses, handles progress and cancellation, stages outputs, and owns final publication.

Trusted Rust callbacks remain useful for built-ins. For third-party plugins, prototype a versioned out-of-process protocol with scoped input handles and staged output access. Use an actual sandbox before treating an untrusted plugin as isolated. Evaluate Wasm for pure extensions and OS isolation for helpers that need native tools. Grant network access separately from local file access. Keep credential and archive-password values out of logs and the job journal.

## Downloads

The desktop binary links Hydra's `hya-ffi` library at the pinned `v1.2.0` source revision. Files launches the same binary as a per-user worker when the Downloads tab requests it. The worker owns the Hydra runtime, queue, and snapshots. The GUI sends commands and reads progress through a Unix socket in the private XDG state directory. Active transfers keep running when the window closes. A restarted worker restores interrupted jobs in the paused state.

Hydra writes into a job-specific directory on the destination filesystem. The worker publishes verified output with a no-replace rename. If another file claims the destination during a transfer, the completed download stays staged for another save attempt. Hydra's private queue can contain complete source URLs so they can be reused on resume.

The browser extension connects through an allowlisted native messaging host. It reads the same appearance preferences as the desktop and uses the same Hydra queue. Automatic capture pauses an eligible browser download and opens a Files window to confirm the name and destination. After confirmation, Hydra validates the transfer in a staging directory before the extension cancels the browser copy. Dismissing the dialog or failing verification resumes the browser download. Trays use StatusNotifierItem on the session bus. Desktop launches relay activation through a private Unix socket so opening Downloads from the browser reuses a running instance.

## Persistence and Linux integration

Use XDG directories for settings, session state, and disposable caches. Start with a versioned settings file for preferences and a transactional store for sessions and job history when durable recovery lands. SQLite is the proposed store. Encode UNIX paths losslessly across persistence and any plugin protocol. Keep index data and thumbnails independently rebuildable.

Keep Wayland clipboard, external drag-and-drop, default applications, desktop launch integration, and Omarchy theme following behind a Linux desktop adapter. Use Freedesktop MIME, Trash, and thumbnail conventions. Let Hyprland own window placement. Treat removable drives and remote locations as explicit capabilities so the UI can explain offline or read-only states.

## Milestones and acceptance

1. **Headless application layer.** Wrap the prototype with the command and event model. Exercise independent tab history, session restoration, generation-based cancellation, local search, and recoverable move and rename operations from the CLI.
2. **Headless end-to-end workflow.** Add an archive location, extraction, image conversion, and batch rename. Make the job interface handle conflicts, progress, missing tools, outputs, partial failure, and cancellation. Validate a fixture that finds an archive, extracts selected entries, converts and renames them, and moves the result.
3. **Desktop integration.** Bind GPUI and GPUI Kit to the same commands. Test keyboard and mouse parity, narrow tiles, Quick Look, progress, focus restoration, clipboard, and drag-and-drop on an actual Hyprland session.
4. **Extension and format expansion.** Add third-party isolation and compatibility checks, then broaden the archive and conversion matrix and evaluate opt-in indexes against live search.

Keep the existing 100,000-entry browsing and search benchmarks. Track p50 and p95 time to first batch, stable sorted view, and first 50 search hits. Extend coverage to cold caches and browsing while extraction or a CPU-heavy conversion runs. Check correctness with non-UTF-8 names, symlinks, external changes, disconnected drives, archive path containment, restart recovery, and cancellation during a multi-file operation.

The current prototype already provides local snapshots, lazy metadata, four headless search modes, worker queues, and single-file copy. The controller, session store, full operation planner, archive and conversion adapters, and third-party plugin host are proposed work. The first release assumes local storage, with read-only archive locations. Benchmark results will determine whether a persistent index and additional worker concurrency improve the workflows enough to justify their cost.
