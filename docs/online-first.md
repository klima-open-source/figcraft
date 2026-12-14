# Online first: organization files

An organization's files live on its server, inside the organization's projects. You open them
from **Home › Projects**, and while one is open every change goes to the server and is kept
there. If the connection drops, you keep working on a copy kept on your computer, and your
changes sync when you reconnect. This page describes what that means today and what is still
to come.

## A file in an organization

- **It lives on the server**, in one of the organization's projects ([server.md](server.md#projects)).
  The server keeps it through the same journal it keeps every published file with, so there is
  no "Save" to the server: every change that reaches it is kept.
- **Home lists it.** Home › Projects shows each project as a folder and its files as cards.
  Opening a card runs `project.open`, which joins the file's live session with the access your
  role gives you (edit, comment or view).
- **New files are made on the server.** **New file** in a project's folder (`project.newFile
  {org, project, name?}`) does three things: it publishes an empty file as your account, moves
  it into the project and opens it live. If the file can't go into the project, the empty file is
  removed again, so nothing is left behind outside it.

## Putting a file in a project, and moving it

New files start on your computer (File › New, Home › New design file, the tab bar's **+**). A
file goes online when it goes into a project:

- **File › Move to project…** (`project.moveOpenFile {org, project}`) works on the open tab.
  A window lists the projects you can add files to, in the organization you pick.
  - A file **on this computer** is kept on the server as yours, goes into the project, and opens
    live in place of its tab. What the tab had unsaved goes with it; the file on disk stays as it
    was last saved, and is no longer the one the organization works on.
  - A file **already on the server** (an organization file, or one you published there) just
    moves to the project you pick.
- **In Home › Projects**, a file card's menu (its **⋯** button, a secondary click, or Shift+F10
  on the focused card) has **Move to another project…**, which opens the same window.
- **Dragging a card** in an open folder shows the other projects as places to drop it; dropping
  it on one moves the file there (`project.moveFile`).

Only the file's owner or the organization's owners and admins may move it ([server.md](server.md#projects));
for anyone else the server says no and the app shows its reason.

## Renaming a file

Anyone who can edit a file renames it (File › Rename, or the file name in the left panel), and the
new name shows for everyone:

- **In the file**: everyone who has it open sees the new name on its tab at once, as with any
  other change.
- **In Home › Projects**: the server takes the file's new name for its listing, so every
  project's folder (and *Your files on the server*, *Shared with you*) shows it. While the page is
  open it asks the server again every 30 seconds.
- **In Home › Recents**: the organization files you opened on this computer show there, above
  the files on disk (`project.recent`). Their names follow the open file, every project listing,
  and, while Recents shows, a fresh look at their projects every 30 seconds.

## The offline copy

While an organization file is open, the app keeps a copy of it in its config folder
(`Offline/<id>/`). The copy is refreshed every 10 seconds while the file changes, and only the
files that changed are written. Each copy holds three files:

| File | What it is |
|---|---|
| `copy.figcraft` | The file as it is in your tab, including what you did that the server doesn't have yet. |
| `confirmed.figcraft` | The server's state the copy was last in step with. |
| `meta.json` | The server, the file's id and name, the way in to it, and who you were in it. |

The way in is the project link, which carries the file's token, just as the preferences carry
your sign-in. The folder is in your own config folder and is never shown in logs or results.

## Working offline

- **The connection drops while the file is open.** Nothing changes from how any live session
  behaves: the tab keeps your edits, says it isn't connected, and reconnects by itself. What you
  did while disconnected goes on top of the server's file when the connection is back.
- **The server can't be reached when you open the file**, for example after restarting the app
  without internet. If a copy is kept, `project.open` opens it in a tab, not connected (`offline:
  true` in the result). The banner says the tab is working offline on the copy and since when it
  has been in step with the server. You edit it as usual. **Try again** (`collab.reconnect`)
  joins the file and puts what you did in the copy on top of the server's file, the way two
  people's edits merge.
- **Nothing is lost.** When something can't go in, the server's file stays as it is and your
  whole version opens beside it as "*name* (offline copy)", unsaved. That happens when the same
  thing was changed both ways, or when you made layers as a client the server no longer knows
  (its session ended while you were away).
- **With no copy**, an unreachable server is an error, as before.

## Not done yet

- **Layers made offline after the server's session ended** open beside the file instead of
  going in. Changes to existing layers merge fine. Merging new layers needs them re-identified
  under the new client id, which is a change to the sync protocol.
- **Automatic sync when the server returns** happens only for a connection that dropped while
  the file was open. A copy opened offline syncs when you choose **Try again**.
- **Listing projects offline.** Home › Projects asks the server, so offline you reach a copy
  only through `project.open` with its file id, or from a tab that is already open. A list of the
  copies kept on this computer is still to come.
- **Old copies are never removed.** A file that was deleted or left its project keeps its copy
  until you delete the `Offline` folder.
- **Copies are written on the interface thread.** The writes are small for typical files, but a
  very large file pauses the window briefly every 10 seconds while it changes.
- **The copy keeps only the document**: no version history, branches or library cache.
- **The browser build has no offline copy**: it has no disk.
