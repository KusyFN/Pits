// The versions of the docs. The newest stable release is the default docs at
// /docs/, main is at /docs/next/, and the other releases that
// scripts/docs-archive.mjs picks are at /docs/<tag>/. Without a stable
// release, main is at /docs/.
import { getCollection } from "astro:content";
import { DOCS_NAV, versionDocHref, type DocGroup } from "./site";

// Set by astro.config.mjs from the release tags at build time.
declare const __PINNA_DOCS_VERSIONS__: {
  stable: string | null;
  next: { label: string; ahead: string | null };
  archived: string[];
};
export const DOCS_VERSIONS = __PINNA_DOCS_VERSIONS__;

/**
 * One version of the docs: `tag` is the release its Markdown comes from
 * (none for main), `prefix` its path under /docs/ ("" for the default docs).
 */
export type DocsVersion = { tag?: string; prefix: string };

export const NEXT: DocsVersion = { prefix: DOCS_VERSIONS.stable ? "next" : "" };

/** Every version, as the menu lists them: main first, then the releases, newest first. */
export const VERSIONS: DocsVersion[] = [
  NEXT,
  ...DOCS_VERSIONS.archived.map((tag) => ({
    tag,
    prefix: tag === DOCS_VERSIONS.stable ? "" : tag,
  })),
];

/** The default docs at /docs/: the newest stable release, or main without one. */
export const DEFAULT: DocsVersion = VERSIONS.find((v) => v.prefix === "") ?? NEXT;

/** "v0.7.0" -> "0.7.0", as the dashboard and the release notes write versions. */
export const versionName = (tag: string) => tag.replace(/^v/, "");

export const isBeta = (tag: string) => /-beta\.\d+$/.test(tag);

/** Page titles by slug ("" is the overview), per release; undefined is main. */
let pages: Promise<Map<string | undefined, Map<string, string>>> | undefined;

function pagesByVersion() {
  pages ??= (async () => {
    const slug = (id: string) => (id === "index" ? "" : id);
    const map = new Map<string | undefined, Map<string, string>>();
    map.set(
      undefined,
      new Map((await getCollection("docs")).map((e) => [slug(e.id), e.data.title])),
    );
    for (const tag of DOCS_VERSIONS.archived) map.set(tag, new Map());
    for (const entry of await getCollection("archive")) {
      const [tag, ...rest] = entry.id.split("/");
      map.get(tag)?.set(slug(rest.join("/")), entry.data.title);
    }
    return map;
  })();
  return pages;
}

/** Whether a version has a page. */
export async function hasPage(version: DocsVersion, slug: string): Promise<boolean> {
  return (await pagesByVersion()).get(version.tag)?.has(slug) ?? false;
}

/** A page in a version, or that version's overview when it doesn't have the page. */
export async function pageIn(version: DocsVersion, slug: string): Promise<string> {
  return versionDocHref((await hasPage(version, slug)) ? slug : "", version.prefix);
}

/**
 * The sidebar of a release: today's structure, without the pages that release
 * doesn't have, and with the pages today's sidebar no longer lists at the end.
 */
export async function navFor(version: DocsVersion): Promise<DocGroup[]> {
  if (!version.tag) return DOCS_NAV;
  const titles = (await pagesByVersion()).get(version.tag) ?? new Map<string, string>();
  const listed = new Set(DOCS_NAV.flatMap((g) => g.items.map((i) => i.slug)));
  const groups = DOCS_NAV.map((g) => ({
    group: g.group,
    items: g.items.filter((i) => titles.has(i.slug)),
  })).filter((g) => g.items.length > 0);
  const others = [...titles]
    .filter(([slug]) => !listed.has(slug))
    .map(([slug, title]) => ({ slug, title }))
    .sort((a, b) => a.title.localeCompare(b.title));
  return others.length > 0 ? [...groups, { group: "More pages", items: others }] : groups;
}

/** What the menu calls a version. */
export function versionLabel(version: DocsVersion): string {
  if (!version.tag) return DOCS_VERSIONS.next.label;
  const name = versionName(version.tag);
  return version.tag === DOCS_VERSIONS.stable ? `${name} (stable)` : name;
}

export type VersionLink = {
  label: string;
  href: string;
  active: boolean;
  /** Whether the link goes to the same page; otherwise to the version's overview. */
  samePage: boolean;
};

/**
 * The version menu for one page: each version links to the same page, or to
 * its overview when it doesn't have that page.
 */
export async function versionLinks(slug: string, current: DocsVersion): Promise<VersionLink[]> {
  return Promise.all(
    VERSIONS.map(async (version) => ({
      label: versionLabel(version),
      href: await pageIn(version, slug),
      active: version.prefix === current.prefix,
      samePage: await hasPage(version, slug),
    })),
  );
}
