# md-interpreter

Serves the Markdown notes of a GitHub repository as a website, on Vercel.
Nothing is built ahead of time: each request reads the notes through the GitHub
API and renders them (math via KaTeX). Vercel's CDN keeps each page for a minute,
so a pushed note shows up within about a minute.

## Layout

- `api/site.rs`: the Vercel function; `vercel.json` sends every path to it.
- `src/lib.rs`: routing and pages. `src/github.rs`: GitHub API. `src/markdown.rs`: Markdown → HTML.
- `public/`: style sheet and KaTeX, served as static files.

## Configuration

| Variable | Value |
|---|---|
| `GITHUB_TOKEN` | Fine-grained token: only the notes repository, *Contents: Read-only* |
| `NOTES_REPO` | The notes repository, as `owner/name` |

The token never leaves the server. Hidden files (`.git`, `.github`…) and files
other than notes and images are never served.

## Run locally

```bash
GITHUB_TOKEN=… NOTES_REPO=owner/name VERCEL_DEV_PORT=8000 cargo run
```

Then open http://localhost:8000.

## Deploy

Import this repository in Vercel (framework preset *Other*, default build
settings) and set the two variables above in the project's environment
variables (mark `GITHUB_TOKEN` as sensitive).
