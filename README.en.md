<p align="center"><img src="assets/logo/yorg-256.png" alt="Yorg logo" width="128"></p>

# Yorg

[Français](README.md) | English

**A lightweight PDF, EPUB and CBZ reader for Windows, written in Rust with GPUI.** A home screen with a grid of covers, a library in the sidebar, and a reader that opens instantly.

![GPL-3.0 license](https://img.shields.io/badge/license-GPL--3.0-blue) ![Windows](https://img.shields.io/badge/platform-Windows-0078D6) ![Rust and GPUI](https://img.shields.io/badge/Rust-GPUI-orange) ![Version 0.1.0-rc.1](https://img.shields.io/badge/version-0.1.0--rc.1-lightgrey)

[![Yorg home screen: the library as a grid of covers](docs/captures/accueil.png)](docs/captures/accueil.png)

Yorg's interface is in French only for now. The books shown in the screenshots belong to their authors and publishers; the contract and the signature are fictional.

## Why Yorg

- **Light.** The home screen is a pure Win32 program (GDI and GDI+): about 1 to 6 MB of memory, measured on the author's PC. The reader uses about 2 MB while it waits.
- **Instant.** The home screen starts the reader hidden and ready, so opening a PDF does not wait for the reader to start.
- **A single window.** Starting Yorg again, or opening a PDF from File Explorer, brings back the existing window.
- **Memory under control.** You can set a memory limit in the settings.
- **Local.** Your data stays on your disk, in `%APPDATA%\LecteurPDF`.

## Features

### Library

The sidebar holds the folders you follow, which can be expanded, and the files you add. The home screen sorts documents into a grid of covers: **En cours** (in progress), **À lire** (to read) and **Terminés** (finished), with a details panel and your reading progress.

### Tabs

Each document opens in its own tab, and a document that is already open comes back to the front. Drag tabs to reorder them; close them with their cross, a middle click or Ctrl+W. The home button places the library over the page you are reading without closing any tab, and the window's cross closes Yorg. Only the last two tabs you left stay ready in memory, without their images. The others reopen at the page where you left them.

### Read

Smooth scrolling, animated jumps, search in the document, zoom, reading mode and full screen. The view button offers one page, two pages, a book whose pages turn, or all pages at a glance. The view, rotation and page color are remembered for each document. On the left, a single panel brings together the library, thumbnails, outline and notes. On the right, the edge of the book shows chapters, ribbons and comments, with a preview of the page when you hover. Pages can be normal, sepia, dark or warm. The grain, set under "Couleur et grain", applies to the window frame and not to the pages.

[![Reading a document in Yorg, with a ribbon, a highlighted passage and a comment](docs/captures/lecture.png)](docs/captures/lecture.png)

EPUB books and CBZ comics open like a PDF: Yorg lays them out in memory when they open, without touching the file. Search, outline, notes, comparison and printing therefore work the same way. Current limits: text size only changes with the zoom, the book's own fonts are not used, and Arabic, Hebrew and Indic scripts are refused, as are locked books (DRM) and CBR files. A protected PDF asks for its password, which Yorg does not keep. Printing (Ctrl+P) shows the sheet as it will come out: chosen pages, color or black and white, two-sided, paper, orientation, and 1, 2 or 4 pages per sheet. You can keep reading meanwhile.

### Annotate

Select text to get an action bar: copy, copy with the reference, highlight in 4 colors, find, search the web, translate. Write comments in place, in a strip under the passage, or put them anywhere on the page; they come back when you hover. A ribbon at the top of a page marks it. Everything is kept per document, beside the PDF, which is not modified, and can be copied as Markdown. A button shows all comments to the right of the page. To share them, "Copie avec les notes" (Ctrl+Shift+S) writes a copy of the PDF that other readers display with its highlights and comments. Navigation history: Alt+Left, Alt+Right.

### Draw and sign

A pen, arrows, frames, text and your signature can be placed on the page, moved and removed. Draw your signature with the mouse or take it from a photo, whose paper background is erased; it stays on your PC. It is a picture of your signature, not a certified electronic signature.

[![A fictional contract with a frame, an arrow, a text and a signature](docs/captures/dessiner.png)](docs/captures/dessiner.png)

### Compare

Two documents, or two places in the same one, are shown side by side. Their scrolling can be linked, with the offset you choose.

[![Two books side by side in Yorg](docs/captures/comparer.png)](docs/captures/comparer.png)

### Fill in and arrange

Fill in a PDF form directly on the page: text, check boxes, choices and lists. "Ranger les pages" (Ctrl+Shift+P) shows every page: drag them, rotate them, remove or extract some, and add another document. In both cases the original stays intact and the result goes into a copy.

[![Arranging pages: every page of the document as a thumbnail](docs/captures/ranger.png)](docs/captures/ranger.png)

### Know the document

The info panel (Ctrl+I) brings together the book's details and your progress. Title, author, publisher, year, ISBN and language are read from the PDF, never looked up online. Anything deduced from the text is marked as such.

[![Document info panel: metadata and progress](docs/captures/infos.png)](docs/captures/infos.png)

### Settings

Eight pages of settings: general, appearance, color and grain, reading, memory, keyboard shortcuts, updates, about.

[![Yorg settings page](docs/captures/parametres.png)](docs/captures/parametres.png)

## Keyboard shortcuts

F1 shows the list in the application.

**Files and window**

| Keys | Action |
| --- | --- |
| Ctrl+O | Open documents (they join the library) |
| Ctrl+Shift+O | Add a folder to the library |
| Ctrl+W | Close the tab (the last one leads back to the library) |
| Alt+Home | Library over the page you are reading |
| Ctrl+P | Print |
| Ctrl+S | Save a copy with notes, drawings and form answers |
| Ctrl+Shift+D | Draw on the pages, sign |
| Ctrl+Shift+K | Compare two documents side by side |
| Ctrl+Shift+P | Arrange the pages |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous tab |
| Ctrl+B | Show or hide the sidebar |
| F11 | Full screen |
| Ctrl+Shift+L | Reading mode (Esc to leave) |
| Ctrl+, | Settings |
| F1 | Keyboard shortcuts |
| Ctrl+Q | Quit Yorg |

**Navigation**

| Keys | Action |
| --- | --- |
| Right, Left | Next or previous page |
| Page Down, Page Up | Next or previous page |
| Down, Up | Scroll |
| Space, Shift+Space | Next or previous screen |
| Home, End | First or last page |
| G | Go to a page (Enter to confirm) |
| Alt+Left, Alt+Right | Go back or forward after a jump |
| Shift+Wheel | Scroll horizontally |

**Zoom and view**

| Keys | Action |
| --- | --- |
| +, - | Zoom in or out |
| Ctrl+Wheel, Ctrl+0 | Zoom around the pointer, 100% zoom |
| W | Fit to width |
| P | Whole page |
| R | Rotate 90 degrees right (Shift+R: left) |
| T | Table of contents |

**Search and selection**

| Keys | Action |
| --- | --- |
| Ctrl+F | Search in the document |
| Enter, Shift+Enter | Next or previous result |
| Ctrl+G, Ctrl+Shift+G | Next or previous result |
| Ctrl+Shift+H | Text selection mode |
| Ctrl+C | Copy the selection |
| Esc | Clear the selection, close the search |

**Ribbons**

| Keys | Action |
| --- | --- |
| Ctrl+D | Add or remove the page's ribbon |

## Memory

Measured in Task Manager on the author's PC. These figures are not a general benchmark.

| Situation | Memory |
| --- | --- |
| Home screen | about 1 to 6 MB |
| Reader waiting | about 2 MB |
| 150-page PDF, 44 MB limit | peak of 38.7 MB |
| 500-page PDF, 44 MB limit | peak of 38.4 MB |

## Where your files are

- Your documents stay where they are: Yorg does not copy or move them.
- The library, reading positions, ribbons and settings are in `%APPDATA%\LecteurPDF`, with one folder per subject: `surlignages` (highlights and comments), `dessins` (drawings), `signatures`, `reponses` (form answers), `couvertures` (covers) and `fiches` (book details).
- Removing a document from the library never deletes the file.

## Privacy

Yorg has no account and no server: your documents and notes are never sent. Two things only connect to the Internet. Updates ask GitHub at most once a day whether a new version exists; a setting turns them off. And **Rechercher sur le web** (search the web) and **Traduire** (translate) in the selection bar open Google in your browser, only when you click them.

## Installation

A first pre-release (0.1.0-rc.1) can be downloaded from the repository's Releases, as an installer or a portable version. The `packaging` folder contains the installer script (Inno Setup), used for each release.

Version numbers stay in `0.x.y` and never go beyond `0.9.x`, with beta, candidate (rc) and final stages. The rules are in [docs/versions.md](docs/versions.md) (in French).

## Build from source

You need Windows and Rust. The `rust-toolchain.toml` file sets the Rust version (1.100.1); rustup installs it the first time you run `cargo`.

```
cargo build --release
```

The programs are written to `target\release`: `Yorg.exe` (the home screen) and `visualiseur.exe` (the reader). To build and install into `%LOCALAPPDATA%\Yorg` with a Start menu shortcut:

```
.\scripts\installer.ps1
```

A GitHub workflow (`.github/workflows/compilation.yml`) builds Yorg on Windows at each push.

## Updates

Yorg installs new stable versions by itself. In the settings, you can choose to be told only, to turn updates off, or to follow beta versions. An update is downloaded while you read, checked with a signature, and installed when you close Yorg. Details: [docs/mises-a-jour.md](docs/mises-a-jour.md) (in French).

## What is in the repository

| Folder | Content |
| --- | --- |
| `crates/accueil` | The Win32 home screen, `Yorg.exe` |
| `crates/lecteur` | The GPUI reader, `visualiseur.exe` |
| `crates/commun` | Shared code (crate `yorg-commun`): theme and settings, library, shortcuts |
| `vendor/gpui-pdf` | Modified copy of gpui-pdf 0.8.3 (MIT), outside the workspace |
| `assets` | Logo and icons |
| `docs/captures` | Screenshots for this README |
| `scripts`, `packaging`, `.github` | Installation, installer, automatic build |

The history of versions is in [CHANGELOG.md](CHANGELOG.md) (in French).

## What Yorg will not do

- No account and no syncing between devices.
- No editing of a PDF's text and no certified electronic signature.
- No reading aloud.
- No system other than Windows for now.

## Thanks

- **hayro**, which reads and renders the PDFs.
- **GPUI**, by Zed Industries, for the reader's interface.
- **gpui-pdf**, by packetThrower; `vendor/gpui-pdf` is a modified copy.
- **Hugeicons**, **Quiet** and **Lucide**, for the icons.

## License

Yorg is published under the **GNU GPL version 3**: see [LICENSE](LICENSE). Publisher: Mcarre.

Yorg builds on other projects, listed in [THIRD_PARTY.md](THIRD_PARTY.md). In particular, `vendor/gpui-pdf` is a **modified** copy of [gpui-pdf](https://github.com/packetThrower/gpui-pdf), under the MIT license (see `vendor/gpui-pdf/LICENSE`). The icons come from [Hugeicons](https://hugeicons.com) and [Quiet](https://github.com/s1dashu/quiet-md), under the MIT license, and from [Lucide](https://lucide.dev), under the ISC license (see `assets/icones/LICENCE-lucide.txt`).
