//! md-interpreter: serves the Markdown notes of a GitHub repository as a website.
//!
//! Nothing is built ahead of time and nothing is read from a local copy: each
//! request reads the notes through the GitHub API and renders them on the fly.
//! Vercel's CDN keeps the rendered pages for a minute (see `PAGE_CACHE`).
//!
//! The notes repository has two top folders, merged into one site:
//!   online/  published notes, the only ones served on Vercel
//!   host/    private notes, shown only on a local run with SHOW_HOST_NOTES=1
//! A note keeps its URL when it moves from one folder to the other.
//!
//! Inside them, every directory is a folder of the site, at any depth, with a
//! page listing its notes and sub-folders (and its `index.md` as introduction).
//! A top-level `folder.name.md` also goes to the folder `folder`.
//!
//! Configuration, through environment variables:
//!   GITHUB_TOKEN     read-only token ("Contents: read") on the notes repository
//!   NOTES_REPO       the notes repository, as owner/name
//!   SHOW_HOST_NOTES  1 to also show host/ (ignored on Vercel)

mod github;
mod markdown;

use std::collections::{BTreeSet, HashSet};
use std::env;

use github::GitHub;
use markdown::{escape, render};

const SITE_TITLE: &str = "Cogito, ergo scribo";
const INDEX_INTRO: &str = "A thought is only half-formed until it meets the page; writing is how it learns what it meant.";

/// Pages: the CDN serves its copy for 60 s, then refreshes it in the background.
const PAGE_CACHE: &str = "public, max-age=0, s-maxage=60, stale-while-revalidate=600";
/// Images and site assets change rarely.
const FILE_CACHE: &str = "public, max-age=300, s-maxage=3600, stale-while-revalidate=86400";
/// Errors are never cached, so a GitHub outage does not outlive itself.
const NO_CACHE: &str = "no-store";

/// The only files of the notes repository served as they are. Notes are
/// served rendered, never raw; anything else stays private.
const RAW_TYPES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("svg", "image/svg+xml"),
    ("webp", "image/webp"),
    ("pdf", "application/pdf"),
];

/// What the function sends back.
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    fn html(body: String) -> Self {
        Reply {
            status: 200,
            content_type: "text/html; charset=utf-8",
            cache_control: PAGE_CACHE,
            location: None,
            body: body.into_bytes(),
        }
    }

    fn file(content_type: &'static str, body: Vec<u8>) -> Self {
        Reply {
            status: 200,
            content_type,
            cache_control: FILE_CACHE,
            location: None,
            body,
        }
    }

    fn error(status: u16, message: &str) -> Self {
        Reply {
            status,
            content_type: "text/plain; charset=utf-8",
            cache_control: NO_CACHE,
            location: None,
            body: message.as_bytes().to_vec(),
        }
    }

    fn uncached(self) -> Self {
        Reply {
            cache_control: NO_CACHE,
            ..self
        }
    }

    fn redirect(location: String) -> Self {
        Reply {
            status: 308,
            content_type: "text/plain; charset=utf-8",
            cache_control: PAGE_CACHE,
            location: Some(location),
            body: Vec::new(),
        }
    }
}

fn not_found() -> Reply {
    let body = "<h1>Page not found</h1>\n\
                <p>This page does not exist, or is no longer published.</p>\n\
                <p><a href=\"/\">Back to the notes</a></p>";
    Reply {
        status: 404,
        // Absolute root: the missing page may be at any depth.
        ..Reply::html(page("Page not found", body, "/", Some(&[])))
    }
    .uncached()
}

/// Answers a request for `path`, as it appears in the URL (percent-encoded).
pub fn respond(path: &str) -> Reply {
    let Some(target) = normalize(&percent_decode(path)) else {
        return not_found();
    };
    if let Some(reply) = asset(&target) {
        return reply;
    }
    if target == "favicon.ico" {
        // Pages declare favicon.svg; answer the old default without asking GitHub.
        return Reply::redirect("/favicon.svg".to_string());
    }
    let github = match GitHub::from_env() {
        Ok(github) => github,
        Err(e) => {
            eprintln!("configuration: {e}");
            return Reply::error(500, &format!("Site misconfigured: {e}"));
        }
    };
    match route(&github, &target) {
        Ok(Some(reply)) => reply,
        Ok(None) => not_found(),
        Err(e) => {
            eprintln!("GitHub: {e}");
            Reply::error(502, "Could not read the notes from GitHub, try again in a moment.")
        }
    }
}

/// Turns a request path into a site path without the leading `/`, with
/// `index.html` for folders. Refuses `..` and hidden files (`.git`, `.github`…).
fn normalize(path: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            p if p.starts_with('.') || p.contains('\\') => return None,
            p => parts.push(p),
        }
    }
    let mut target = parts.join("/");
    if target.is_empty() {
        target.push_str("index.html");
    } else if path.ends_with('/') {
        target.push_str("/index.html");
    }
    Some(target)
}

/// Embeds files of `public/` in the binary, so the function serves its own
/// assets wherever it runs.
macro_rules! assets {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/public/", $path)))),*]
    };
}

/// Site assets: style sheet and KaTeX (math rendering).
const ASSETS: &[(&str, &[u8])] = assets![
    "style.css",
    "favicon.svg",
    "katex/katex.min.css",
    "katex/katex.min.js",
    "katex/fonts/KaTeX_AMS-Regular.woff2",
    "katex/fonts/KaTeX_Caligraphic-Bold.woff2",
    "katex/fonts/KaTeX_Caligraphic-Regular.woff2",
    "katex/fonts/KaTeX_Fraktur-Bold.woff2",
    "katex/fonts/KaTeX_Fraktur-Regular.woff2",
    "katex/fonts/KaTeX_Main-Bold.woff2",
    "katex/fonts/KaTeX_Main-BoldItalic.woff2",
    "katex/fonts/KaTeX_Main-Italic.woff2",
    "katex/fonts/KaTeX_Main-Regular.woff2",
    "katex/fonts/KaTeX_Math-BoldItalic.woff2",
    "katex/fonts/KaTeX_Math-Italic.woff2",
    "katex/fonts/KaTeX_SansSerif-Bold.woff2",
    "katex/fonts/KaTeX_SansSerif-Italic.woff2",
    "katex/fonts/KaTeX_SansSerif-Regular.woff2",
    "katex/fonts/KaTeX_Script-Regular.woff2",
    "katex/fonts/KaTeX_Size1-Regular.woff2",
    "katex/fonts/KaTeX_Size2-Regular.woff2",
    "katex/fonts/KaTeX_Size3-Regular.woff2",
    "katex/fonts/KaTeX_Size4-Regular.woff2",
    "katex/fonts/KaTeX_Typewriter-Regular.woff2",
];

fn asset(target: &str) -> Option<Reply> {
    let (path, body) = ASSETS.iter().find(|(path, _)| *path == target)?;
    let content_type = match path.rsplit('.').next() {
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript",
        Some("svg") => "image/svg+xml",
        _ => "font/woff2",
    };
    Some(Reply::file(content_type, body.to_vec()))
}

// ---------- Notes folders ----------

const ONLINE: &str = "online";
const HOST: &str = "host";
const SHOW_HOST_ENV: &str = "SHOW_HOST_NOTES";
/// Variables that only exist on Vercel's servers.
const VERCEL_VARS: &[&str] = &["VERCEL", "VERCEL_ENV", "VERCEL_URL", "VERCEL_IPC_PATH"];

/// True when the private `host/` notes may be shown. It fails closed: they
/// are shown only when asked for (SHOW_HOST_NOTES=1) and never on Vercel,
/// so a missing or misplaced variable hides them instead of publishing them.
fn show_host() -> bool {
    let asked = env::var(SHOW_HOST_ENV).is_ok_and(|v| v.trim() == "1");
    let on_vercel = VERCEL_VARS.iter().any(|v| env::var_os(v).is_some());
    if asked && on_vercel {
        eprintln!("warning: {SHOW_HOST_ENV} is ignored on Vercel, host/ stays private");
    }
    asked && !on_vercel
}

/// A file of the site: its path inside `online/` or `host/`, and in the repository.
struct File {
    rel: String,
    path: String,
    host: bool,
}

/// The files of `online/` (and of `host/` when allowed), hidden ones excluded.
/// Everything else in the repository is never served. If both folders hold
/// the same path, the online one wins.
fn site_files(github: &GitHub) -> Result<Vec<File>, String> {
    let mut roots = vec![(ONLINE, false)];
    if show_host() {
        roots.push((HOST, true));
    }
    let tree = github.tree()?;
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for (root, host) in roots {
        let prefix = format!("{root}/");
        for path in &tree {
            let Some(rel) = path.strip_prefix(&prefix) else { continue };
            if rel.split('/').any(|part| part.starts_with('.')) {
                continue;
            }
            if !seen.insert(rel.to_string()) {
                eprintln!("warning: {path} is hidden by {ONLINE}/{rel}");
                continue;
            }
            files.push(File {
                rel: rel.to_string(),
                path: path.clone(),
                host,
            });
        }
    }
    Ok(files)
}

// ---------- Routing ----------

/// A note of the repository and the URL it is served at.
struct Source {
    /// Path in the repository.
    path: String,
    /// Path inside `online/` or `host/`, without `.md`.
    stem: String,
    href: String,
    host: bool,
}

/// A note or a folder, as shown in a list.
struct Note {
    title: String,
    href: String,
    /// Date of its last commit, ISO 8601 (sorts as text).
    date: String,
    host: bool,
    /// For a folder: the number of notes it holds, at any depth.
    count: Option<usize>,
}

fn route(github: &GitHub, target: &str) -> Result<Option<Reply>, String> {
    let files = site_files(github)?;
    let notes: Vec<Source> = files
        .iter()
        .filter_map(|file| {
            let stem = file.rel.strip_suffix(".md")?;
            Some(Source {
                path: file.path.clone(),
                stem: stem.to_string(),
                href: format!("{}.html", output_stem(stem)),
                host: file.host,
            })
        })
        .collect();
    let folders = folders_of(&notes);
    let is_folder = |f: &str| f.is_empty() || folders.iter().any(|x| x == f);

    // The page of a folder is its `index.html`; the home page is the root's.
    let folder = if target == "index.html" { Some("") } else { target.strip_suffix("/index.html") };
    if let Some(folder) = folder.filter(|f| is_folder(f)) {
        return folder_page(github, folder, &notes).map(Some);
    }
    if !target.is_empty() && is_folder(target) {
        // Relative links of the folder page need the trailing slash.
        return Ok(Some(Reply::redirect(format!("/{}/", url_encode(target)))));
    }
    if let Some(note) = notes.iter().find(|n| n.href == target) {
        return note_page(github, note);
    }
    let extension = target.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let raw_type = RAW_TYPES
        .iter()
        .find(|(ext, _)| Some(*ext) == extension.as_deref())
        .map(|(_, t)| *t);
    if let Some(content_type) = raw_type {
        if let Some(file) = files.iter().find(|f| f.rel == target) {
            return Ok(github.file(&file.path)?.map(|body| Reply::file(content_type, body)));
        }
    }
    Ok(None)
}

/// Folder holding a page or a folder: `a/b/c.html` → `a/b`, `c.html` → ``
/// (the root, whose page is the home page).
fn parent(href: &str) -> &str {
    href.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn folder_href(folder: &str) -> String {
    if folder.is_empty() {
        "index.html".to_string()
    } else {
        format!("{folder}/index.html")
    }
}

/// Every folder that holds a note, at any depth: real directories as well as
/// the virtual folders of `folder.name.md`.
fn folders_of(notes: &[Source]) -> Vec<String> {
    let mut folders = BTreeSet::new();
    for note in notes {
        let mut folder = parent(&note.href);
        while !folder.is_empty() {
            folders.insert(folder.to_string());
            folder = parent(folder);
        }
    }
    folders.into_iter().collect()
}

/// Breadcrumb levels for a page in `folder`: each folder from the top down to
/// `folder` itself, as (name, href).
fn trail_of(folder: &str) -> Vec<(String, String)> {
    let mut trail = Vec::new();
    let mut path = String::new();
    for part in folder.split('/').filter(|p| !p.is_empty()) {
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(part);
        trail.push((part.to_string(), folder_href(&path)));
    }
    trail
}

/// Base for flat links (`[x](other.md)`): a virtual-folder note resolves them
/// from the notes root, any other note from its own folder.
fn link_root(note: &Source, root: &str) -> String {
    if split_folder(&note.stem).is_some() {
        root.to_string()
    } else {
        String::new()
    }
}

/// Title, date and text of each note, read in one go.
fn load(github: &GitHub, notes: &[&Source]) -> Result<Vec<(Note, String)>, String> {
    let paths: Vec<&str> = notes.iter().map(|n| n.path.as_str()).collect();
    let infos = github.notes(&paths)?;
    Ok(notes
        .iter()
        .zip(infos)
        .map(|(source, (text, date))| {
            let note = Note {
                title: title_of(&text, &source.stem),
                href: source.href.clone(),
                date,
                host: source.host,
                count: None,
            };
            (note, text)
        })
        .collect())
}

/// Folders first, then the most recent first.
fn sort(notes: &mut [Note]) {
    notes.sort_by(|a, b| {
        b.count
            .is_some()
            .cmp(&a.count.is_some())
            .then_with(|| b.date.cmp(&a.date))
            .then_with(|| a.title.cmp(&b.title))
    });
}

/// Page of a folder, or the home page for ``: its notes and its sub-folders.
/// A sub-folder is dated by its latest note and marked host only if all its
/// notes are. An `index.md` in the folder is shown as its introduction.
fn folder_page(github: &GitHub, folder: &str, notes: &[Source]) -> Result<Reply, String> {
    let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
    let below: Vec<&Source> = notes.iter().filter(|n| n.href.starts_with(&prefix)).collect();
    let index_href = folder_href(folder);
    let index = below.iter().copied().find(|n| n.href == index_href);

    let mut intro = None;
    let mut entries: Vec<Note> = Vec::new();
    let mut subfolders: Vec<Note> = Vec::new();
    let mut all_host = true;
    for (note, text) in load(github, &below)? {
        all_host &= note.host;
        if note.href == index_href {
            intro = Some(text);
            continue;
        }
        let Some((name, _)) = note.href[prefix.len()..].split_once('/') else {
            entries.push(note);
            continue;
        };
        let href = format!("{prefix}{name}/index.html");
        match subfolders.iter_mut().find(|s| s.href == href) {
            Some(sub) => {
                if sub.date < note.date {
                    sub.date = note.date;
                }
                sub.host &= note.host;
                sub.count = sub.count.map(|n| n + 1);
            }
            None => subfolders.push(Note {
                title: format!("{name}/"),
                href,
                date: note.date,
                host: note.host,
                count: Some(1),
            }),
        }
    }
    entries.append(&mut subfolders);
    sort(&mut entries);

    let root = "../".repeat(folder.split('/').filter(|p| !p.is_empty()).count());
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let heading = match (intro, index) {
        (Some(text), Some(index)) => rewrite_md_links(&render(&text), &link_root(index, &root)),
        _ if folder.is_empty() => format!(
            "<h1>{}</h1>\n<p>{}</p>",
            escape(SITE_TITLE),
            escape(INDEX_INTRO)
        ),
        _ => format!("<h1>{}</h1>", escape(name)),
    };
    let list = match (entries.is_empty(), folder.is_empty()) {
        (false, _) => note_list(&entries, &prefix),
        (true, true) => "<p>No notes yet.</p>".to_string(),
        (true, false) => String::new(),
    };
    if folder.is_empty() {
        let body = format!("{heading}\n{list}");
        return Ok(Reply::html(page(SITE_TITLE, &body, "", None)));
    }
    let body = format!("{}\n{list}", mark_byline(&heading, all_host));
    let levels = trail_of(parent(folder));
    let trail: Vec<(&str, &str)> = levels.iter().map(|(l, h)| (l.as_str(), h.as_str())).collect();
    Ok(Reply::html(page(name, &body, &root, Some(&trail))))
}

fn note_page(github: &GitHub, note: &Source) -> Result<Option<Reply>, String> {
    let Some(bytes) = github.file(&note.path)? else {
        return Ok(None);
    };
    let md = String::from_utf8_lossy(&bytes);
    let title = title_of(&md, &note.stem);
    let root = "../".repeat(note.href.matches('/').count());
    let html = rewrite_md_links(&render(&md), &link_root(note, &root));
    let body = format!("<article>\n{}\n</article>", mark_byline(&html, note.host));
    let levels = trail_of(parent(&note.href));
    let trail: Vec<(&str, &str)> = levels.iter().map(|(l, h)| (l.as_str(), h.as_str())).collect();
    Ok(Some(Reply::html(page(&title, &body, &root, Some(&trail)))))
}

// ---------- Pages ----------

/// First `# ` heading of a note, or its name if it has none.
fn title_of(md: &str, stem: &str) -> String {
    md.lines()
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            let out = output_stem(stem);
            out.rsplit('/').next().unwrap_or(&out).to_string()
        })
}

/// A top-level note named `folder.name.md` belongs to the virtual folder `folder`
/// (one level only: `a.b.c.md` is note `b.c` in folder `a`).
fn split_folder(stem: &str) -> Option<(&str, &str)> {
    if stem.contains('/') {
        return None;
    }
    stem.split_once('.').filter(|(f, n)| !f.is_empty() && !n.is_empty())
}

/// URL path (without `.html`) of a note stem.
fn output_stem(stem: &str) -> String {
    match split_folder(stem) {
        Some((folder, name)) => format!("{folder}/{name}"),
        None => stem.to_string(),
    }
}

fn note_list(notes: &[Note], base: &str) -> String {
    let items: Vec<String> = notes
        .iter()
        .map(|n| {
            let href = n.href.strip_prefix(base).unwrap_or(&n.href);
            let mut meta = String::new();
            if let Some(count) = n.count {
                let s = if count == 1 { "" } else { "s" };
                meta.push_str(&format!("<span class=\"count\">{count} note{s}</span>"));
            }
            if n.host {
                meta.push_str(HOST_TAG);
            }
            meta.push_str(&format!("<time>{}</time>", n.date.get(..10).unwrap_or("")));
            let class = if n.count.is_some() { " class=\"folder\"" } else { "" };
            format!(
                "<li{class}><a href=\"{}\"><span class=\"title\">{}</span>\
                 <span class=\"meta\">{meta}</span></a></li>",
                url_encode(href),
                escape(&n.title)
            )
        })
        .collect();
    format!("<ul class=\"notes\">\n{}\n</ul>", items.join("\n"))
}

/// Shows line 3 of a note (`*projet · 2026-12-26*`, a paragraph in italics
/// right under the title) as metadata, and puts the host tag of a private
/// page there too.
fn mark_byline(html: &str, host: bool) -> String {
    let tag = if host { HOST_TAG } else { "" };
    let Some(end) = html.find("</h1>").map(|i| i + "</h1>".len()) else {
        return if host { format!("<p class=\"byline\">{tag}</p>\n{html}") } else { html.to_string() };
    };
    let (head, rest) = html.split_at(end);
    let rest = rest.trim_start();
    let line = rest.strip_prefix("<p><em>").and_then(|inner| {
        let close = inner.find("</em></p>")?;
        let text = &inner[..close];
        // The whole paragraph, and a single italic run.
        (!text.contains("</p>") && !text.contains("</em>"))
            .then(|| (text, &inner[close + "</em></p>".len()..]))
    });
    match line {
        Some((text, after)) => {
            let sep = if host { " " } else { "" };
            format!("{head}\n<p class=\"byline\">{text}{sep}{tag}</p>{after}")
        }
        None if host => format!("{head}\n<p class=\"byline\">{tag}</p>\n{rest}"),
        None => html.to_string(),
    }
}

/// Marks a private note, on a local run only.
const HOST_TAG: &str = "<span class=\"tag\" title=\"Private: not published online\">host</span>";

/// Builds a page. `trail` lists the folders between the home page and this
/// page as (label, href relative to the site root); the last one is the parent.
/// The header shows them, but not the page itself: its title is right below.
/// The home page passes `None` and has no breadcrumb.
fn page(title: &str, body: &str, root: &str, trail: Option<&[(&str, &str)]>) -> String {
    let mut nav = String::new();
    if let Some(trail) = trail {
        let mut crumbs = format!("<a href=\"{root}index.html\">{}</a>", escape(SITE_TITLE));
        for (label, href) in trail {
            crumbs.push_str(&format!(
                "<span class=\"sep\">/</span><a href=\"{root}{}\">{}</a>",
                url_encode(href),
                escape(label)
            ));
        }
        let parent = trail.last().map_or("index.html".to_string(), |(_, h)| url_encode(h));
        nav = format!(
            "<a class=\"back\" href=\"{root}{parent}\" title=\"Back (Esc)\" aria-label=\"Back\">←</a>\
             <nav class=\"crumbs\">{crumbs}</nav>"
        );
    }
    // KaTeX is only loaded on pages that contain math.
    let (math_head, math_script) = if body.contains("class=\"math ") {
        (
            format!(
                "<link rel=\"stylesheet\" href=\"{root}katex/katex.min.css\">\n\
                 <script defer src=\"{root}katex/katex.min.js\"></script>\n"
            ),
            r#"<script>
// Draws the math spans produced by the Markdown interpreter. A broken formula
// is shown in red instead of breaking the page.
document.addEventListener("DOMContentLoaded", function () {
  if (!window.katex) return;
  document.querySelectorAll(".math").forEach(function (el) {
    katex.render(el.textContent, el, {
      displayMode: el.classList.contains("math-display"),
      throwOnError: false
    });
  });
});
</script>
"#,
        )
    } else {
        (String::new(), "")
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<link rel="stylesheet" href="{root}style.css">
<link rel="icon" href="{root}favicon.svg" type="image/svg+xml">
{math_head}</head>
<body>
<header>{nav}</header>
<main>
{body}
</main>
<script>
// Smart back: return in history when we came from this site (keeps the scroll
// position), otherwise go up to the parent page. Esc does the same.
(function () {{
  var back = document.querySelector("header .back");
  if (!back) return;
  function goBack(e) {{
    var ref = document.referrer;
    if (ref && new URL(ref).origin === location.origin && history.length > 1) {{
      if (e) e.preventDefault();
      history.back();
    }} else if (!e) {{
      location.href = back.href;
    }}
  }}
  back.addEventListener("click", goBack);
  document.addEventListener("keydown", function (e) {{
    if (e.key === "Escape" && !e.ctrlKey && !e.metaKey && !e.altKey) goBack(null);
  }});
}})();
</script>
{math_script}</body>
</html>
"#,
        title = escape(title),
    )
}

/// Links between notes (`[see](other.md)`) point to the rendered page.
/// `root` is the path from the current page back to the site root; it is used
/// for flat links (no `/`) so `folder.name.md` resolves from anywhere.
fn rewrite_md_links(html: &str, root: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(p) = rest.find("href=\"") {
        let start = p + 6;
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('"') else { break };
        let url = &rest[..end];
        let (path, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
        match path.strip_suffix(".md") {
            Some(stem) if !url.contains(':') => {
                if !stem.contains('/') {
                    out.push_str(root);
                    out.push_str(&output_stem(stem));
                } else {
                    out.push_str(stem);
                }
                out.push_str(".html");
                out.push_str(fragment);
            }
            _ => out.push_str(url),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn url_encode(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) if b[i] == b'%' => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_paths() {
        assert_eq!(normalize("/").as_deref(), Some("index.html"));
        assert_eq!(normalize("").as_deref(), Some("index.html"));
        assert_eq!(normalize("/blueprint/").as_deref(), Some("blueprint/index.html"));
        assert_eq!(normalize("/blueprint").as_deref(), Some("blueprint"));
        assert_eq!(normalize("/a//b.html").as_deref(), Some("a/b.html"));
    }

    #[test]
    fn normalize_refuses_hidden_and_parent() {
        assert_eq!(normalize("/.git/config"), None);
        assert_eq!(normalize("/a/../b"), None);
        assert_eq!(normalize("/.github/workflows/x.yml"), None);
        assert_eq!(normalize("/a\\b"), None);
    }

    #[test]
    fn assets_are_embedded() {
        assert!(asset("style.css").is_some());
        assert!(asset("katex/fonts/KaTeX_Main-Regular.woff2").is_some());
        assert!(asset("katex/LICENSE").is_none());
        assert_eq!(percent_decode("/nvidia%20noca.html"), "/nvidia noca.html");
    }

    #[test]
    fn folders_and_titles() {
        assert_eq!(output_stem("blueprint.ctlp"), "blueprint/ctlp");
        assert_eq!(output_stem("a.b.c"), "a/b.c");
        assert_eq!(output_stem("sub/x.y"), "sub/x.y");
        assert_eq!(parent("a/b/c.html"), "a/b");
        assert_eq!(parent("a/b"), "a");
        assert_eq!(parent("top.html"), "");
        assert_eq!(folder_href(""), "index.html");
        assert_eq!(
            trail_of("a/b"),
            vec![
                ("a".to_string(), "a/index.html".to_string()),
                ("b".to_string(), "a/b/index.html".to_string())
            ]
        );
        assert!(trail_of("").is_empty());
        let h = "<h1 id=\"t\">T</h1>\n<p><em>proj · 2026-12-26</em></p>\n<p>Intro</p>";
        assert_eq!(
            mark_byline(h, false),
            "<h1 id=\"t\">T</h1>\n<p class=\"byline\">proj · 2026-12-26</p>\n<p>Intro</p>"
        );
        assert!(mark_byline(h, true).contains("2026-12-26 <span class=\"tag\""));
        let mixed = "<h1 id=\"t\">T</h1>\n<p><em>a</em> b <em>c</em></p>";
        assert_eq!(mark_byline(mixed, false), mixed);
        assert!(mark_byline(mixed, true).starts_with("<h1 id=\"t\">T</h1>\n<p class=\"byline\"><span"));
        let note = |href: &str| Source {
            path: String::new(),
            stem: String::new(),
            href: href.to_string(),
            host: false,
        };
        let notes = [note("a/b/c.html"), note("blueprint/ctlp.html"), note("top.html")];
        assert_eq!(folders_of(&notes), ["a", "a/b", "blueprint"]);
        assert_eq!(title_of("intro\n# Hello \n", "x"), "Hello");
        assert_eq!(title_of("no heading", "blueprint.ctlp"), "ctlp");
    }
}
