### Open files (#180)

macOS starts processes from Terminal, SSH and Finder with a soft limit of
256 descriptors (`launchctl limit maxfiles`). `open_files::raise_limit`,
first thing in `main` and once in the UI checks' harness, raises the soft
`RLIMIT_NOFILE` towards the hard limit, at most to 10 240 (`OPEN_MAX`, the
most macOS's `setrlimit` accepts), and never lowers it. `ui.inspect`
reports `open_files` (the count from `/dev/fd`, the soft and hard limits
and the budget).

The app's own use is small and bounded: each archive connection holds the
database, its WAL and its shared-memory file; the indexer's workers (at
most six) and the developed-thumbnail renderer's two threads each hold the
RAW they are reading; thumbnails and caches are written and closed. The
budget, `open_files::BUDGET`, is 128, half the launch limit, so even one
descriptor leaked per photo of a 120-photo session exceeds it. Two checks
hold the app to it: `ui_check::a_long_library_session_stays_within_the_open_file_budget`
runs a session in a process of its own (120 photos indexed, scrolled to
the end, every tenth opened in Develop and back, an edit pasted onto all
of them, a dozen in a debug build, so every thumbnail is developed and
the cache trimmed) and checks the peak count and that shutdown returns to
the starting count; control demo step 7 checks the real app's count and
raised limit while surveying.
Measured (release, M2, load about 60): 4 descriptors at the start, 15 at
most while indexing, 17 at most in the whole session, 4 after shutdown.

The UI checks used to leak instead: a shown Slint window keeps its
component alive until hidden, and with it the `Rc<Editor>` and
`Rc<LibraryController>` its callbacks hold and their archive connections.
The harness never hid its window, so each check left about ten
descriptors open, about 250 by the end of a run; at macOS's 256 the
parallel checks then failed with "Too many open files" and "unable to
open database file". `Harness` now hides its window on drop, and a run
returns to the same handful of descriptors between checks.
