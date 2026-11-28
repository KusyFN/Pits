// Build the Pagefind search indexes from dist/.
//
// Each version of the docs gets its own index, so that a search finds pages
// of the version being read: the default docs and the rest of the site in
// dist/pagefind/, and each other version (/docs/next/, /docs/v0.6.0/) in its
// own pagefind/ folder, such as dist/docs/next/pagefind/.
//
// A page's URL is relative to its index's folder: the search prefixes it with
// the folder the index is served from, which carries the deployment base path
// ("/pinna/" for GitHub Pages project sites).
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";

import { close, createIndex } from "pagefind";

const DIST = path.resolve("dist");
const VERSION_DIR = /^(next|v\d[^/]*)$/;

async function* htmlFiles(dir, skip = () => false) {
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "pagefind" || skip(full)) continue;
      yield* htmlFiles(full, skip);
    } else if (entry.name.endsWith(".html")) {
      yield full;
    }
  }
}

/** Index the pages under `dir` into `dir`/pagefind/; a version without pages to search gets none. */
async function buildIndex(dir, skip) {
  const { index, errors } = await createIndex({ verbose: false });
  if (!index) {
    console.error("pagefind: could not create index");
    for (const error of errors) console.error(`  ${error}`);
    process.exit(1);
  }

  let pages = 0;
  let searchable = 0;
  for await (const file of htmlFiles(dir, skip)) {
    const rel = path.relative(DIST, file).split(path.sep).join("/");
    if (rel === "404.html") continue;

    const url = path.relative(dir, file).split(path.sep).join("/").replace(/index\.html$/, "");
    const content = await readFile(file, "utf8");
    // A redirect has nothing to find.
    if (content.includes("data-pagefind-body")) searchable += 1;
    const { errors: fileErrors } = await index.addHTMLFile({ sourcePath: rel, url, content });
    for (const error of fileErrors) console.warn(`pagefind: ${rel}: ${error}`);
    pages += 1;
  }
  if (searchable === 0) {
    await index.deleteIndex();
    return;
  }

  const { errors: writeErrors, outputPath } = await index.writeFiles({
    outputPath: path.join(dir, "pagefind"),
  });
  for (const error of writeErrors) console.error(`pagefind: ${error}`);

  const entry = JSON.parse(await readFile(path.join(outputPath, "pagefind-entry.json"), "utf8"));
  const indexed = Object.values(entry.languages).reduce(
    (sum, language) => sum + language.page_count,
    0,
  );
  console.log(
    `pagefind: scanned ${pages} pages, indexed ${indexed} -> ${path.relative(process.cwd(), outputPath)}`,
  );
}

const DOCS = path.join(DIST, "docs");
const versions = (await readdir(DOCS, { withFileTypes: true }))
  .filter((entry) => entry.isDirectory() && VERSION_DIR.test(entry.name))
  .map((entry) => path.join(DOCS, entry.name));

await buildIndex(DIST, (dir) => versions.includes(dir));
for (const dir of versions) await buildIndex(dir);
await close();
