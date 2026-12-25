# md-interpreter

Serves the Markdown notes of a GitHub repository as a website, on Vercel.
Nothing is built ahead of time: each request reads the notes through the GitHub
API and renders them (math via KaTeX). Vercel's CDN keeps each page for a minute,
so a pushed note shows up within about a minute.

## Notes repository

Only two top folders of the notes repository are read, and merged into one site:

- `online/`: published notes, the only ones served on Vercel.
- `host/`: private notes, shown only on a local run with `SHOW_HOST_NOTES=1`,
  marked *host*. They are never shown on Vercel, even if the variable is set.

A note keeps its URL when it moves from one folder to the other: to publish
`host/x.md`, move it to `online/x.md`.

Inside them, every directory is a folder of the site, at any depth:
`online/projet/a.md` is served at `/projet/a.html`, and `/projet/` lists the
folder's notes and sub-folders. An `index.md` in a directory becomes the
introduction of its folder page. Images next to a note are served too, and
links between notes use relative paths (`[see](other.md)`, `../up.md`). A
top-level `projet.a.md` also goes to the folder `projet/`.

## Layout

- `src/main.rs`: the server (`vercel_runtime`); Vercel sends it every request.
- `src/lib.rs`: routing and pages. `src/github.rs`: GitHub API. `src/markdown.rs`: Markdown → HTML.
- `public/`: style sheet and KaTeX, embedded in the binary.

## Configuration

| Variable | Value |
|---|---|
| `GITHUB_TOKEN` | Fine-grained token: only the notes repository, *Contents: Read-only* |
| `NOTES_REPO` | The notes repository, as `owner/name` |
| `SHOW_HOST_NOTES` | `1` to also show `host/` (local runs only) |

The token never leaves the server. Hidden files (`.git`, `.github`…) and files
other than notes and images are never served.

## Run locally

```bash
GITHUB_TOKEN=… NOTES_REPO=owner/name SHOW_HOST_NOTES=1 VERCEL_DEV_PORT=8000 cargo run
```

Then open http://localhost:8000.

## Deploy

Import this repository in Vercel (framework preset *Rust*, default build
settings) and set the two variables above in the project's environment
variables, for Production only (mark `GITHUB_TOKEN` as sensitive).
