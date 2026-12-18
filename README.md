# gmbox

A single-executable, read-only mbox reader with a Gmail look and feel.

```
gmbox                       # asks which mbox to open
gmbox path/to/mail.mbox     # or pass it on the command line
```

On startup gmbox lists every `*.mbox` file it finds next to the executable
(and in the current directory), and you pick one by number or type a path.

What it does:

* **Indexes** the mbox into a SQLite database with an FTS5 full-text index.
  The index file sits next to the mbox with the same name and a `.db`
  extension (`adele.mbox` -> `adele.db`), so it is rebuilt automatically if
  the mbox changes size or modification time (`--reindex` forces a rebuild).
* **Never writes to the mbox.**  It is opened read-only; only the index file
  and the read/unread state (also in the index) are written.
* **Serves a Gmail-style reader** on `127.0.0.1` and opens it in the browser.
  Reading only: no compose, reply, delete or other editing controls.
* **Search** implements the Gmail search operators documented at
  <https://support.google.com/mail/answer/7190>, translated into a full-text
  query plus SQL filters over the index:

  | Operator | Meaning |
  | --- | --- |
  | `from:x` `to:x` `cc:x` `bcc:x` | matches a participant (accepts `:me`) |
  | `subject:x` | matches the subject |
  | `label:x` / `category:x` | matches a Gmail or category label |
  | `has:attachment` | has an attachment |
  | `has:youtube` `has:drive` `has:document` `has:spreadsheet` `has:presentation` | links to Google services found in the message |
  | `has:yellow-star` and the other star/bang/check/info glyphs | starred messages (an mbox export keeps no star colour) |
  | `has:userlabels` / `has:nouserlabels` | has / has no user labels |
  | `is:unread` `is:read` `is:starred` `is:important` `is:muted` `is:snoozed` `is:inbox` `is:draft` `is:sent` | message state |
  | `in:archive` `in:snoozed` `in:chats` `in:inbox` `in:spam` | folder the message is in |
  | `in:anywhere` | search everywhere, including spam and trash |
  | `newer:x` / `after:x` | sent after `x` (`2024-01-31`, `2024/01/31` or `01/31/2024`) |
  | `older:x` / `before:x` | sent before `x` |
  | `newer_than:30d` `older_than:1y` | relative dates (`d`, `w`, `m`, `y`) |
  | `size:1000000` `larger:10M` `smaller:50K` | message size (`K`, `M`, `G`, `T`) |
  | `filename:report.pdf` | an attachment with that name |
  | `deliveredto:x` | the `Delivered-To` header |
  | `rfc822msgid:x` | the `Message-ID` |
  | `header:Name` / `header:Name:Value` | any other header, e.g. `header:X-Spam-Status:No` |
  | `list:x` | mailing-list headers mentioning `x` |
  | `"exact phrase"` | exact phrase |
  | `+word` | the word must be present |
  | `-word`, `-operator:x` | exclude |
  | `a AND b`, `a OR b`, `a b` | combine (juxtaposition means AND) |
  | `(a b)`, `{a b}`, `a AROUND 10 b` | grouping, OR group, near-match |
  | `subject:(invoice OR payment)` | an operator applied to a group |

* **Labels** found in the mbox (Google's `X-Gmail-Labels`) are listed in the
  sidebar with message counts; click one to browse it, and use the header
  button to sort the list by size or A&ndash;Z.  Categories show up too.
* **Sortable columns**: the conversation list has a header row &mdash; *From*,
  *Subject*, the attachment icon and *Date* &mdash; and clicking a column sorts
  by it, clicking it again reverses the direction.  The active column shows an
  arrow and the choice is remembered between sessions.  Sorting happens in the
  database (`/api/list?sort=&nbsp;=sender|subject|attachments|messages|unread|size|date&dir=asc|desc`),
  so it applies to the whole result set rather than just the visible page, and
  threads with a missing sender, subject or date always sort last.
* The list and the reading pane are separated by a **draggable divider**
  (drag to resize, double-click to reset to the default split), and each side
  remembers its own size.  Clicking the **account icon in the top-right
  corner** offers a *Split view* menu with two arrangements — **Vertical**,
  list above the message (the default), or **Horizontal**, list left of the
  message — with a check mark on the active one.  The choice is remembered
  between sessions and applies immediately, even with a message already open.
  With no message open the list uses the whole pane.
* Threads are grouped by `X-GM-THRID` when present, otherwise by the root
  `Message-ID` of the reply chain.  HTML mail is sanitised before display.
* **Attachments**: clicking a chip shows what can be shown — images render in
  an in-app viewer, PDFs open in an embedded viewer and text-ish files are
  displayed as text — while anything else (zip, xlsx, docx, …) downloads
  immediately with its original file name.  Every chip also has a download
  button, the preview has a download button of its own, and `Esc` closes the
  preview.  Inline images referenced by `cid:` in the message body are
  rewritten to the attachment endpoint, falling back to the message's inline
  images when an export omits the Content-ID.

Options: `-m/--mbox <path>`, `-p/--port <n>`, `--no-browser`, `--reindex`.

Keyboard: `/` focus search, `j`/`k` move, `Enter`/`o` open, `u` back,
`Esc` close, `r` refresh.

## Building a Windows executable

`./build-windows.sh` cross-compiles the whole thing into a single
`dist/gmbox-x86_64.exe` that runs on Windows 10/11 (x86-64) with nothing else
installed — no MSVC, no Docker, no administrator rights, and no runtime
dependencies, because the web UI, the fonts and a bundled SQLite (with FTS5)
are all compiled into the binary.

```sh
./build-windows.sh                              # -> dist/gmbox-x86_64.exe
./build-windows.sh --clean                      # rebuild from scratch
GMBOX_WIN_TARGET=aarch64-pc-windows-gnullvm ./build-windows.sh
```

The script bootstraps itself: it downloads Zig 0.13.0 into `.toolchain/zig` if
it is not already there, adds the `x86_64-pc-windows-gnu` Rust target, installs
`cargo-zigbuild`, then builds.  Zig supplies the MinGW-w64 headers and C runtime
needed to compile the bundled SQLite, which is why no cross gcc is required.

Two Windows details are handled for you:

* the executable is marked as a **console** application (Zig links GUI
  subsystems by default) so the startup prompt for the mbox location has
  somewhere to write and read;
* if it is ever launched without a console, `gmbox` detects that and picks the
  first `.mbox` next to the executable instead of waiting for input forever.

To use it: copy `gmbox-x86_64.exe` to a Windows PC, put your `.mbox` file in the
same folder and double-click it — it offers the files it finds, builds the
search index beside the mbox (`same name`, extension `.db`), and opens the
reader in your browser.  The mbox is only ever opened for reading.

## Stopping it

Press **Enter** in the console window (or type `q` and press Enter) and gmbox
prints `Stopped.` and exits; `Ctrl+C`, `Ctrl+Break` and closing the window do
the same thing on Windows.  If it was started from a shell, `Ctrl-C` works
everywhere.  Every run appends to `gmbox.log` next to the executable, so there
is always a record of where the mbox was, whether the index was reused and how
the run ended.

### What a list row represents

A row is a conversation, and every field in it — sender, subject, snippet and
date — comes from the **newest** message in that thread, ignoring messages that
carry no subject at all.  Opening the conversation therefore lands on that same
message (`3 of 3`, say) rather than on the oldest one, so the preview you
clicked and the message on screen always agree; `k`/`j` walk back through the
earlier messages.  Sorting by subject uses that same subject, and threads with
no subject at all sort last in both directions.
