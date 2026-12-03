<div align="center">

<img src="docs/banner.png" alt="Design Desk: a quiet desktop workspace for design work, all on your machine" />

Design tools are great at making things and bad at remembering why. Design Desk keeps the thinking around the work: the brief, the research, the process you followed, the decisions you made and what you learned. No accounts, no cloud, no subscription. If you use more than one device, it can sync them through a small server you run yourself.

[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-backend-CE422B?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev)
[![TypeScript](https://img.shields.io/badge/TypeScript-5-3178C6?logo=typescript&logoColor=white)](https://www.typescriptlang.org)
[![SQLite](https://img.shields.io/badge/SQLite-local%20first-003B57?logo=sqlite&logoColor=white)](#where-your-data-lives)

<br />

<img src="docs/hero.png" alt="Design Desk: the dashboard, a project's design process and the ideas board" />

</div>

<br />

## Features

- **A dashboard that stays useful.** What's in progress, what you opened recently, a scratchpad for stray thoughts and your starred resources. No charts, no streaks.
- **A workspace for every project.** Name, description, status (Planning, In Progress, Completed, Archived), category and an optional cover. Inside: **Overview** (brief, problem, audience, goals), **Research** (notes, competitor analysis, references), **Design process**, **Design decisions**, **Assets and references** and **Reflection**. Not every project needs every section, so hide the ones you don't want.
- **A design process you own.** A reusable six-stage checklist (Discovery, Research, Structure, Visual Design, Prototyping and Testing, Delivery) to start new projects from. Edit it, add to it, remove from it. A project gets its own copy, so changing one never touches the other. It's a guide, not a rulebook.
- **Decisions with reasons.** Record what you chose (layout, colour, type, interaction) and, more importantly, why. Newest first, so you build a history you can actually use in a case study.
- **Context you can hand over.** "Share context" turns a project into one tidy markdown summary (brief, goals, research, progress, decisions with their reasons, reflection). Copy it, or write it as `DESIGN-CONTEXT.md` into the project's repo so an AI assistant or a collaborator can pick the project up without a recap.
- **A resource library.** Eight categories, search, tags, personal notes on *why* each one is useful, and a star to pin favourites to the dashboard. It starts with a few classics you can delete.
- **Ideas, quickly.** Type a thought and press Enter. Paste a link and it becomes an idea with a URL. Add an image, notes and tags later, or never.
- **Notes that get out of the way.** A plain writing space with autosave, tags, pinning and search.
- **Saves as you type.** Fields save themselves a moment after you stop typing, and again when you leave them or close the page. There is no save button to forget.
- **Light and dark.** Follows your system and can be switched in the sidebar.
- **Local and private.** One SQLite file on your computer. Links open in your normal browser. Unless you turn on sync, the app makes no network requests of its own.
- **Sync, if you want it.** Connect your devices to your own server (a small Docker container) and they stay in step. Every device keeps a full copy, so it all still works offline; changes go up when the server is reachable. See [Sync between devices](#sync-between-devices).

## Screenshots

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/projects.png" width="420" /><br /><sub>Projects</sub></td>
    <td align="center"><img src="docs/screenshots/process.png" width="420" /><br /><sub>A project's design process, with progress per stage</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/decisions.png" width="420" /><br /><sub>Design decisions and the reasons behind them</sub></td>
    <td align="center"><img src="docs/screenshots/resources.png" width="420" /><br /><sub>The resource library</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/ideas.png" width="420" /><br /><sub>Ideas and inspiration</sub></td>
    <td align="center"><img src="docs/screenshots/notes.png" width="420" /><br /><sub>Notes</sub></td>
  </tr>
</table>

<sub>All projects, notes and ideas shown are invented demo content.</sub>

## How it works

| Layer | What it does |
| --- | --- |
| **Tauri 2** | A small native shell around the system webview, so the app is a light Rust binary rather than a bundled browser. |
| **SQLite (`rusqlite`)** | All data lives in one file. SQLite is compiled in, so there is nothing to install. Migrations are tracked with `PRAGMA user_version`. |
| **Generic CRUD** | `core/src/db.rs` exposes `list`, `insert`, `update` and `delete` for a whitelist of tables. Table names come from the whitelist, column names are checked against the schema, and values are always bound parameters. The UI never needs a Rust command per entity. |
| **Project bookkeeping** | Writing anything that belongs to a project (a note, a decision, a checklist step) bumps its "modified" date in the same transaction. |
| **Sync** | Triggers record each local change. A sync sends them to the server and applies what other devices sent. Merging is per field, so edits to different fields of one project never clash; for the same field the newest edit wins, and a delete beats an edit. Row ids are random, so devices adding things offline never collide. Details at the top of `core/src/sync.rs`. |
| **React + TypeScript** | One file per section in `src/pages`. A small hash router, no UI framework. |
| **Design tokens** | Every colour, size and space is a CSS variable in `tokens.css`, so restyling the whole app starts in one file. |

```
core/src/            shared by the app and the server
├── schema.rs        tables, migrations, default process, starter resources
├── db.rs            connection, migrations, generic CRUD, tests
└── sync.rs          change tracking and merging, tests in sync/tests.rs

server/              the sync server (axum), Dockerfile and compose file

src-tauri/src/
├── commands.rs      Tauri commands exposed to the UI
├── sync_client.rs   background sync with the server
├── summary.rs       project summary for Share context
└── main.rs          app setup

src/
├── pages/           dashboard, projects, workspace, process, resources, ideas, notes
├── components/      modal, autosave text, link list, process editor, sidebar
├── lib/             API wrapper, router, hooks, helpers
└── styles/          tokens.css (the look) and app.css (the layout)
```

## Build it

You need [Node](https://nodejs.org), [Rust](https://rustup.rs) and Tauri's system dependencies. On Arch that is `webkit2gtk-4.1` and a C compiler; other platforms are covered in the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```sh
git clone git@github.com:0sian/Design-Desk.git
cd Design-Desk
npm install
npm run dev        # development window with hot reload
npm run build      # release binary: target/release/design-desk
```

The first Rust build takes a minute or two. On Linux, `npm run install-app` then puts Design Desk in your app launcher (it installs the binary to `~/.local/bin`, plus an icon and a `.desktop` entry, no root needed). Re-run it after rebuilding to update.

To run the tests (database, sync, server):

```sh
cargo test
```

Built and tested on Linux. Tauri also targets Windows and macOS, but I haven't tried them.

## Where your data lives

Everything is in one file: `~/.local/share/dev.designdesk.app/design-desk.db` on Linux. Images are stored inside it, so backing up or moving Design Desk is copying that one file. With sync on, the server holds a copy too and keeps a daily backup of it.

## Sync between devices

Optional. You need somewhere to run a small Docker container that your devices can reach, ideally behind HTTPS.

1. **Run the server.** On the machine that will host it:
   ```sh
   echo "DD_TOKEN=$(openssl rand -hex 32)" > server/.env   # the shared secret
   docker compose -f server/docker-compose.yml up -d --build
   ```
   It listens on `127.0.0.1:8097`. Put a reverse proxy with HTTPS in front of it (for Caddy: `desk.example.com { reverse_proxy 127.0.0.1:8097 }`): every request carries the token. Data and daily backups (last 14) are in the `design-desk-data` volume. Settings are listed at the top of `server/src/main.rs`.
2. **Connect your main device first.** In the app, open **Sync** (bottom of the sidebar), enter the server address and the token, and press Connect. The first device to connect uploads its data.
3. **Then the others.** Every later device takes the server's copy. If it has data of its own, the app asks first, and saves it to a `design-desk-before-sync-….db` file next to the database before replacing it.

The sidebar shows the sync state. A project's linked folder (for Share context) stays per device, since paths differ between computers.

## Roadmap

- [ ] Reorder checklist steps and stages
- [ ] Markdown in notes
- [ ] Export and import as a backup from inside the app
- [ ] A desktop launcher and packaged installers
- [ ] Windows and macOS builds
- [ ] A proper visual design pass

## License

[MIT](LICENSE)

## Credits

Built with [Tauri](https://tauri.app), [React](https://react.dev) and [SQLite](https://sqlite.org).
