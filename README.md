# Catppuccin Reader

A GNOME PDF reader that reflows PDFs into comfortable text in Catppuccin Mocha colours.

- contents sidebar (resizable, follows where you are), bookmarks, tabs for several PDFs
- formulas drawn as text, figures kept in place, code, footnotes, references, two-column papers
- space-bar preview in GNOME Files (Sushi plugin): space opens the reader directly

```
./install.sh                      # ~/.local (PREFIX=/usr/local for all users)
xdg-mime default io.github.catppuccin_reader.desktop application/pdf
ctp-reader --version
```

Shortcuts: Ctrl+O open, Ctrl+T new tab, Ctrl+W close tab, Ctrl+Tab next tab, F9 contents,
Ctrl+D bookmark, Ctrl+B bookmarks, Ctrl+± text size, Ctrl+Shift+F next font, F1 about.
