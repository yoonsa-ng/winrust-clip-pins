# ClipPins

A small Win+V clipboard panel for [WinRust](https://github.com/HuhDept/WinRust), as a separate program. It is not part of WinRust and contains none of its code.

- No limit on pinned items, and they don't count toward the history.
- Pins keep their place when you copy or paste them.
- Pins survive a restart. They are saved encrypted for your Windows account. The history stays in memory only.
- Copies that password managers mark as private are not kept.
- No network access and no admin rights.

On its first start it also copies in the text pins from Windows' own Win+V panel.

## Build and install

Needs Rust 1.88 or newer and an installed WinRust.

```powershell
.\build.ps1
.\install.ps1
```

`install.ps1` turns off WinRust's own Win+V and Win+E shortcuts, then adds two mods: this panel on Win+V, and WinRust's file manager on Win+E. `uninstall.ps1` in `%USERPROFILE%\WinRust-Clipboard` undoes both and leaves your saved pins there.

## Keys

| Key | Action |
| --- | --- |
| Enter or click | Paste |
| Ctrl+P | Pin or unpin |
| Tab | Switch between Pinned and Recent |
| Delete | Remove, when the search box is empty |
| Typing | Search text in both lists |

Tested only on Windows 11 with WinRust 0.8.8. Written with the help of an AI assistant (Claude Code).

## License

[MIT](LICENSE)
