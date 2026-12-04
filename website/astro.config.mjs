import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "astro/config";
import { satteri } from "@astrojs/markdown-satteri";
import sitemap from "@astrojs/sitemap";
import tailwindcss from "@tailwindcss/vite";

import { SITE_BASE, SITE_URL } from "./site.config.mjs";
import { screenshotPictures } from "./src/lib/screenshot.mjs";
import {
  extractArchive,
  newestStable,
  nextVersion,
  pickVersions,
  releaseTags,
} from "./scripts/docs-archive.mjs";

const base = SITE_BASE.replace(/\/+$/, "");

// The project's release key: the browser installer checks a release's
// signature against it (ADR 0022). Never a developer's own key.
const RELEASE_KEY = readFileSync(new URL("../keys/release.pub", import.meta.url), "utf8").trim();

/**
 * The commit the site was built from: the footer shows its hash, and the docs'
 * version menu says which release `git describe` finds it on or ahead of.
 * Outside a git checkout the footer says "unknown".
 */
function git(...args) {
  try {
    return execFileSync("git", args, {
      cwd: new URL(".", import.meta.url),
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return "";
  }
}
const SITE_VERSION = {
  describe: git("describe", "--tags", "--always", "--dirty") || "unknown",
  commit: git("rev-parse", "HEAD"),
};

/**
 * The released versions of the docs: each listed release's Markdown and
 * diagrams, copied out of git for the `archive` collection. A withdrawn
 * release is left out, as the update service leaves it out. The newest stable
 * release is the default docs at /docs/, main is at /docs/next/, and the other
 * releases are at /docs/<tag>/. Without a stable release, main is at /docs/.
 */
const REPO = fileURLToPath(new URL("..", import.meta.url));
const ARCHIVE = fileURLToPath(new URL("../build/docs-archive/", import.meta.url));
const WITHDRAWN = JSON.parse(
  readFileSync(new URL("../services/updates/withdrawn.json", import.meta.url), "utf8"),
);
const ARCHIVED = pickVersions(git("tag", "--list", "v*").split("\n").filter(Boolean), WITHDRAWN);
extractArchive(REPO, ARCHIVED, ARCHIVE);
const STABLE = newestStable(ARCHIVED);
/**
 * The releases the docs' Release notes page lists, newest first, with the
 * date of their tag: the stable releases, and the betas newer than them. Their notes come from releases/ in this checkout, so a
 * correction there reaches every version of the page.
 */
const TAG_DATES = new Map(
  git("for-each-ref", "--format=%(refname:lstrip=2) %(creatordate:short)", "refs/tags/v*")
    .split("\n")
    .filter(Boolean)
    .map((line) => line.split(" ")),
);
const RELEASES = releaseTags([...TAG_DATES.keys()], WITHDRAWN).map((tag) => ({
  tag,
  date: TAG_DATES.get(tag),
}));
const DOCS_VERSIONS = {
  stable: STABLE,
  next: nextVersion(SITE_VERSION.describe),
  archived: ARCHIVED,
  releases: RELEASES,
};

/** The release a Markdown file comes from ("v0.7.0"), or null for main. */
function archivedVersion(fileURL) {
  const file = fileURL ? fileURLToPath(fileURL) : "";
  return file.startsWith(ARCHIVE) ? file.slice(ARCHIVE.length).split(/[\\/]/)[0] : null;
}

/** Where a Markdown file's version lives under /docs/: "" for the default docs, "next", or its tag. */
function docsPrefix(fileURL) {
  const version = archivedVersion(fileURL);
  if (version) return version === STABLE ? "" : version;
  return STABLE ? "next" : "";
}

/**
 * A site-absolute link in the docs stays within its version
 * ("/docs/flash/" -> "/docs/v0.6.0/flash/"); the rest of the site has only
 * one version.
 */
function versionedPath(value, prefix) {
  if (prefix && value.startsWith("/docs/")) {
    return `/docs/${prefix}${value.slice("/docs".length)}`;
  }
  return value;
}

/**
 * Search engines get the default docs. The sitemap leaves out the next and
 * older versions, and the pages that only main has, whose default address
 * leads on to the next docs.
 */
const pageNames = (dir) =>
  readdirSync(dir).filter((f) => f.endsWith(".md")).map((f) => f.slice(0, -3));
const MAIN_ONLY = STABLE
  ? pageNames(new URL("./src/content/docs/", import.meta.url)).filter(
      (page) => !pageNames(`${ARCHIVE}${STABLE}/docs/`).includes(page),
    )
  : [];
function inSitemap(page) {
  const path = new URL(page).pathname.slice(base.length);
  if (/^\/docs\/(next|v\d[^/]*)\//.test(path)) return false;
  return !MAIN_ONLY.some((name) => path === `/docs/${name}/`);
}

/**
 * Markdown links are written site-absolute ("/docs/build/"). Prefix them with
 * the deployment base path so they keep working on GitHub Pages project sites.
 */
const basePathLinks = ({ fileURL }) => {
  const prefix = docsPrefix(fileURL);
  return {
    name: "base-path-links",
    element: {
      filter: ["a", "img"],
      visit(node, ctx) {
        for (const prop of ["href", "src"]) {
          const value = node.properties?.[prop];
          if (
            typeof value === "string" &&
            value.startsWith("/") &&
            !value.startsWith("//")
          ) {
            ctx.setProperty(node, prop, `${base}${versionedPath(value, prefix)}`);
          }
        }
      },
    },
  };
};

/**
 * A diagram is written as an image on a line of its own,
 * `![What it shows](/diagrams/overview.svg "Caption")`, and drawn inline from
 * `src/diagrams/`, so that it takes the page's colours in light and dark and
 * its links work. Site-absolute links in it get the base path, as Markdown
 * links do. An archived page draws its version's diagram.
 */
const DIAGRAM = /\/diagrams\/([a-z0-9-]+\.svg)$/;
const escapeHtml = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const inlineDiagrams = ({ fileURL }) => {
  const version = archivedVersion(fileURL);
  const prefix = docsPrefix(fileURL);
  const dir = version
    ? new URL(`../build/docs-archive/${version}/diagrams/`, import.meta.url)
    : new URL("./src/diagrams/", import.meta.url);
  return {
    name: "inline-diagrams",
    element: {
      filter: ["p"],
      visit(node, ctx) {
        const elements = node.children.filter((c) => c.type === "element");
        const img = elements[0];
        const name = img?.tagName === "img" && String(img.properties?.src ?? "").match(DIAGRAM)?.[1];
        if (!name || elements.length !== 1 || ctx.textContent(node).trim() !== "") return;
        const svg = readFileSync(new URL(name, dir), "utf8")
          .trim()
          .replace(/href="(\/(?!\/)[^"]*)"/g, (_, path) => `href="${base}${versionedPath(path, prefix)}"`)
          .replace("<svg", `<svg aria-label="${escapeHtml(String(img.properties.alt ?? ""))}"`);
        const title = img.properties.title;
        const caption = title ? `<figcaption>${escapeHtml(String(title))}</figcaption>` : "";
        ctx.replaceNode(node, {
          type: "raw",
          value: `<figure class="diagram" data-pagefind-ignore><div class="diagram-scroll">${svg}</div>${caption}</figure>`,
        });
      },
    },
  };
};

/**
 * A dashboard screenshot is written as an image on a line of its own,
 * `![What it shows](/screenshots/people.webp)`, and drawn as
 * components/Screenshot.astro draws it (lib/screenshot.mjs): light or dark
 * with the page's theme, the phone layout on a phone. The images are at
 * SCREENSHOTS_URL, outside git, so every version of the docs shows the newest.
 */
const SCREENSHOT = /^\/screenshots\/([a-z0-9-]+)\.webp$/;
const themedScreenshots = {
  name: "themed-screenshots",
  element: {
    filter: ["p"],
    visit(node, ctx) {
      const elements = node.children.filter((c) => c.type === "element");
      const img = elements[0];
      const name = img?.tagName === "img" && String(img.properties?.src ?? "").match(SCREENSHOT)?.[1];
      if (!name || elements.length !== 1 || ctx.textContent(node).trim() !== "") return;
      const pictures = screenshotPictures(name, String(img.properties.alt ?? ""));
      ctx.replaceNode(node, {
        type: "raw",
        value: `<figure class="shot-figure" data-pagefind-ignore><div class="shot">${pictures}</div></figure>`,
      });
    },
  },
};

/**
 * The Release notes page draws releases/<version>.md one after the other,
 * under a heading of its own for each release. A notes file's title goes, its
 * other headings move down a level, and their ids start with the version, so
 * that the sections of different releases ("Highlights", "Fixed") get
 * different anchors.
 */
const RELEASE_NOTES = fileURLToPath(new URL("../releases/", import.meta.url));
const releaseNoteHeadings = ({ fileURL }) => {
  const file = fileURL ? fileURLToPath(fileURL) : "";
  const version = file.startsWith(RELEASE_NOTES) ? file.slice(RELEASE_NOTES.length, -".md".length) : null;
  const used = new Map();
  return {
    name: "release-note-headings",
    element: {
      filter: ["h1", "h2", "h3", "h4", "h5"],
      visit(node, ctx) {
        if (!version) return;
        if (node.tagName === "h1") {
          ctx.removeNode(node);
          return;
        }
        const slug = ctx
          .textContent(node)
          .toLowerCase()
          .replace(/[^\p{L}\p{N}\s-]/gu, "")
          .trim()
          .replace(/\s+/g, "-");
        const count = used.get(slug) ?? 0;
        used.set(slug, count + 1);
        ctx.setField(node, "tagName", `h${Number(node.tagName[1]) + 1}`);
        ctx.setProperty(node, "id", `${version}-${slug}${count ? `-${count}` : ""}`);
      },
    },
  };
};

/**
 * Wrap each table in a scroll container so wide tables scroll horizontally
 * on narrow screens instead of squashing their columns.
 */
const tableScroll = {
  name: "table-scroll",
  element: {
    filter: ["table"],
    visit(node, ctx) {
      ctx.wrapNode(node, {
        type: "element",
        tagName: "div",
        properties: { className: ["table-wrap"] },
        children: [],
      });
    },
  },
};

export default defineConfig({
  site: SITE_URL,
  base: SITE_BASE,

  // Keep HTML-aware whitespace (the v6 behaviour) and minify otherwise.
  compressHTML: true,

  vite: {
    plugins: [tailwindcss()],
    define: {
      __PINNA_RELEASE_KEY__: JSON.stringify(RELEASE_KEY),
      __PINNA_SITE_VERSION__: JSON.stringify(SITE_VERSION),
      __PINNA_DOCS_VERSIONS__: JSON.stringify(DOCS_VERSIONS),
    },
    // The design system lives in ../design (shared with the dashboard).
    server: { fs: { allow: [".."] } },
  },

  integrations: [sitemap({ filter: inSitemap })],

  markdown: {
    processor: satteri({ hastPlugins: [inlineDiagrams, themedScreenshots, basePathLinks, releaseNoteHeadings, tableScroll] }),
    shikiConfig: {
      themes: {
        light: "github-light-default",
        dark: "github-dark-default",
      },
    },
  },
});
