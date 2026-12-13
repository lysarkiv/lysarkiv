# Native file and folder panels

All desktop file and folder choices go through `library/picker.rs`.
On macOS they use `NSOpenPanel`, including export destinations (a folder
choice, not a save-file panel). Prompts, messages, file/folder flags,
folder-creation flags and initial directories are kept in the picker
functions.

The panels are asynchronous sheets on the Library and Develop window, the
window their result applies to, even when Settings is in front. That window
is brought forward (and un-minimised) first, as `runModal` brought its panel
forward.
`beginSheetModalForWindow:completionHandler:` returns immediately.
There is never a nested modal event loop: calling `runModal` from a
winit event handler, even through a Slint timer, can re-enter winit when
the panel is resized. That caused the non-unwinding abort in #334.

The native completion block only stores the path, cancellation or error
and wakes the future. Slint resumes the caller on the UI thread after
the native callback returns. Callers hold no controller borrow while
waiting. A UI-thread guard permits only one panel; another request is
ignored like Cancel and cannot replace the first request's continuation.
After completion, the guard is released and a panel can open again.
Explicit command paths still run synchronously, including their errors.
No library schema changes are involved.

In test mode, the same asynchronous path uses a pending panel stand-in
instead of AppKit. `ui_check/picker_checks.rs` checks Choose, Cancel,
failure, duplicate requests and applying results through the real UI
callbacks and command registry. Its opt-in headless event queue runs
Slint continuations without a native event loop. Other checks keep their
existing platform. The control channel cannot resize or dismiss a real
native sheet, so the control demo still supplies explicit paths; native
resize/move/dismiss checks require macOS UI interaction.
