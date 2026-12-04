import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";

const schema = z.object({
  title: z.string(),
  description: z.string().optional(),
});

const docs = defineCollection({
  loader: glob({ base: "./src/content/docs", pattern: "**/*.md" }),
  schema,
});

/**
 * Older versions of the docs, copied out of git by astro.config.mjs into
 * build/docs-archive/<tag>/docs/. The id is "<tag>/<page>", with the tag as
 * written: the default id would turn "v0.7.0" into "v070".
 */
const archive = defineCollection({
  loader: glob({
    base: "../build/docs-archive",
    pattern: "*/docs/**/*.md",
    generateId: ({ entry }) => entry.replace(/\.md$/, "").replace("/docs/", "/"),
  }),
  schema,
});

/**
 * The release notes, releases/<version>.md, for the docs' Release notes page.
 * They have no frontmatter. The id is the version as written ("0.9.0-beta.6").
 */
const releaseNotes = defineCollection({
  loader: glob({
    base: "../releases",
    pattern: "*.md",
    generateId: ({ entry }) => entry.replace(/\.md$/, ""),
  }),
});

export const collections = { docs, archive, releaseNotes };
