# Pinna website

Static site for the project: a landing page plus documentation with sidebar
navigation and full-text search. Built with [Astro](https://astro.build) and
[Tailwind CSS](https://tailwindcss.com); search is
[Pagefind](https://pagefind.app). Deployed to GitHub Pages by
`.github/workflows/deploy-site.yml`.

## Commands

```sh
npm install
npm run dev        # http://localhost:4321/pinna/ — search is a placeholder in dev
npm run build      # dist/ + Pagefind index in dist/pagefind/
npm run preview    # serve the built site
npm run check      # astro check (types)
```

The build runs `astro build` followed by `scripts/pagefind.mjs`, which indexes
`dist/`: one index for the default docs and the rest of the site, and one for
each other version of the docs.

## Where it is published

Both values live in `site.config.mjs` and can be overridden per build:

| Variable | Default | Notes |
| --- | --- | --- |
| `SITE_URL` | `https://getpinna.dev` | Used for canonical URLs and the sitemap |
| `SITE_BASE` | `/` | The path the site is served under, such as `/pinna` for a project page |

```sh
# a GitHub Pages project page under /pinna:
SITE_URL=https://elsbrock.github.io SITE_BASE=/pinna npm run build
```

Publishing requires **Settings → Pages → Source: GitHub Actions** in the
repository once; every push to `main` that touches `website/**` then deploys,
and so does publishing a release, which adds its docs to the version menu.

## Structure

| Path | What |
| --- | --- |
| `src/pages/index.astro` | Landing page |
| `src/pages/features.astro` | Features page: the feature sections, their diagrams and dashboard screenshots |
| `src/lib/screenshot.mjs` | Dashboard screenshots, light and dark, laptop and phone, for `Screenshot.astro`, `ScreenshotTabs.astro` and the docs' `![…](/screenshots/<name>.webp)`. The images are at `SCREENSHOTS_URL` (`site.config.mjs`), not in git: `just screenshots` takes them, `just screenshots-upload` publishes them |
| `src/pages/docs/[...slug].astro` | Docs route (one page per Markdown entry, in every version) |
| `src/content/docs/*.md` | Docs content on `main`, served at `/docs/next/` |
| `src/lib/versions.ts`, `scripts/docs-archive.mjs` | Docs versions: which releases, where each one lives, the menu |
| `src/layouts/` | Base layout and the docs layout (header, sidebar, pager) |
| `src/components/` | Header, footer, sidebar, search, icons, logo, and the device drawings (`DeviceDrawing.astro`, staged and animated in the hero by `RingDemo.astro`) |
| `src/lib/site.ts` | Site constants, sidebar structure, link helpers |
| `src/styles/global.css` | Imports the design system (`../design/`), plus site-only styles: chips, cards, docs prose, Shiki and Pagefind theming |
| `astro.config.mjs` | Base/site, Sätteri Markdown plugins, Shiki themes |

Content is adapted from the repository's `README.md`, `docs/adr/` and
`docs/runbook-first-flash.md`; the site is self-contained and does not read
those files at build time.

## Versions of the docs

`/docs/` shows the newest stable release. `main`, which is ahead of every
release, is at `/docs/next/`. Every other stable release, and the newest beta
while it is newer than the newest stable release, is at `/docs/<tag>/`, such
as `/docs/v0.6.0/`. A release listed in `services/updates/withdrawn.json` is
left out. Without a stable release tag, as in a shallow clone, `main` is at
`/docs/`.

At build time `astro.config.mjs` reads the release tags, and copies each
release's Markdown and diagrams out of git into `../build/docs-archive/`,
where the `archive` content collection reads them. Today's layout renders
every version, and each version has its own search index. A version other
than `/docs/` says which one it is, and stays out of the sitemap and search
engines. A page that only `main` has redirects from `/docs/<page>/` to
`/docs/next/<page>/`, and `/docs/<stable tag>/<page>/` redirects to
`/docs/<page>/`.

To see a change to the docs, open it under `/docs/next/`.

## Notes

- **Markdown links** are written site-absolute (`/docs/build/`). The
  `base-path-links` plugin in `astro.config.mjs` prepends `base`, so they work
  both at `/pinna/...` and at a domain root, and keeps them within their
  version of the docs (`/docs/next/build/`).
- **Tables** are wrapped in a scroll container (`table-scroll` plugin) so wide
  tables do not squash on mobile.
- **After changing the Markdown pipeline** (plugins, Shiki config), clear the
  content cache or Astro will reuse the previously rendered HTML:

  ```sh
  rm -rf node_modules/.astro && npm run build
  ```

- **Search** is only available in a built site; `npm run dev` shows a
  placeholder input.
- Colours, type, fonts and component classes come from the shared design
  system in `../design/` (see its README). Dark mode follows
  `prefers-color-scheme`; there is no toggle. `npm run build` fails if
  `design/tokens.css` is stale; `npm run check` also runs the ring tests.
