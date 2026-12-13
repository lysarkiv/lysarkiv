## Help and the command line

### Help menu

- **Photo Workflow Lab User Guide** opens this guide in your browser. It
  comes with the app, so it works offline; links to other documents go to
  the project on GitHub.
- **Keyboard Shortcuts** opens the [Keyboard shortcuts](keyboard-shortcuts.md#keyboard-shortcuts)
  on their own page.
- **Command Line Tool…** shows where `pwl` is, how to use it and
  **Install in ~/.local/bin** (below).

### Command line

`pwl` renders and exports RAWs and imports presets from Terminal, through
the app's own develop and preset import. It comes inside the app, as
`Photo Workflow Lab.app/Contents/MacOS/pwl`. **Help ▸ Command Line Tool…**
shows its full path, which you can copy, and **Install in ~/.local/bin**
puts a link to it at `~/.local/bin/pwl`, making the folder if it is
missing, so Terminal finds it as `pwl`. Install never asks for an
administrator password; it replaces an older link there but never a file
that is not a link. The link follows the app, so after moving the app,
install again. Install is turned off while the app runs from a disk image
or another disk under `/Volumes`, or from the temporary copy macOS makes
of an app opened straight from Downloads, because that link would break
when the app quits or the disk is ejected. Move Photo Workflow Lab to
Applications, open it from there, and Install.

If Terminal says `command not found: pwl`, `~/.local/bin`
is not on its PATH; the dialog shows the line that adds it:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

Then, in a new Terminal window:

```sh
pwl --help                                         # the commands
pwl presets import ~/Downloads/Presets --dry-run   # review, write nothing
pwl presets import ~/Downloads/Presets             # import
pwl export photo.RAF -d ~/Pictures/Export          # export a JPEG
```

`pwl <command> --help` shows a command's options (`render`, `export`,
`presets`).
