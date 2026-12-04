// The released versions of the docs, read from the release tags in git.
//
// The menu lists every stable release, and the newest beta while it is newer
// than the newest stable release. A tag in services/updates/withdrawn.json is
// left out, as the update service leaves it out. The newest stable release is
// the default docs at /docs/; main is at /docs/next/. Each listed tag's
// Markdown and diagrams are copied out of git into build/docs-archive/<tag>/,
// where the `archive` content collection reads them; the current layout
// renders them.
import { execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

/** Release tags, as the release workflow accepts them. */
const TAG = /^v(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/;

/** The parts of a release tag, or null for any other tag. */
export function parseTag(tag) {
  const m = TAG.exec(tag);
  if (!m) return null;
  return {
    tag,
    core: [Number(m[1]), Number(m[2]), Number(m[3])],
    beta: m[4] === undefined ? null : Number(m[4]),
  };
}

/** Semantic version order: a beta comes before its release. */
function compare(a, b) {
  for (let i = 0; i < 3; i++) {
    if (a.core[i] !== b.core[i]) return a.core[i] - b.core[i];
  }
  if (a.beta === b.beta) return 0;
  if (a.beta === null) return 1;
  if (b.beta === null) return -1;
  return a.beta - b.beta;
}

/**
 * The tags the version menu lists, newest first: every stable release, and
 * the newest beta when it is newer than the newest stable release.
 */
export function pickVersions(tags, withdrawn = []) {
  const skip = new Set(withdrawn);
  const releases = tags
    .filter((tag) => !skip.has(tag))
    .map(parseTag)
    .filter(Boolean)
    .sort((a, b) => compare(b, a));
  const stable = releases.filter((r) => r.beta === null);
  const newestBeta = releases.find((r) => r.beta !== null);
  const picked =
    newestBeta && (stable.length === 0 || compare(newestBeta, stable[0]) > 0)
      ? [newestBeta, ...stable]
      : stable;
  return picked.map((r) => r.tag);
}

/**
 * The release tags whose notes the docs show, newest first: every stable
 * release, and the betas newer than the newest one. A stable release's notes
 * cover every change since the stable release before it, betas included.
 * Withdrawn tags are left out.
 */
export function releaseTags(tags, withdrawn = []) {
  const skip = new Set(withdrawn);
  const releases = tags
    .filter((tag) => !skip.has(tag))
    .map(parseTag)
    .filter(Boolean)
    .sort((a, b) => compare(b, a));
  const stable = releases.find((r) => r.beta === null);
  return releases
    .filter((r) => r.beta === null || !stable || compare(r, stable) > 0)
    .map((r) => r.tag);
}

/** The newest stable release among the picked tags, or null without one. */
export function newestStable(picked) {
  return picked.find((tag) => parseTag(tag)?.beta === null) ?? null;
}

/**
 * What the menu calls the docs built from main, from `git describe --tags`:
 * "Next (0.8.0)" when the build is exactly on a release tag, otherwise
 * "Next (unreleased)" with the release it is ahead of.
 */
export function nextVersion(describe) {
  if (parseTag(describe)) return { label: `Next (${describe.slice(1)})`, ahead: null };
  const m = /^(v\d+\.\d+\.\d+(?:-beta\.\d+)?)(?:-\d+-g[0-9a-f]+)?(?:-dirty)?$/.exec(describe);
  return { label: "Next (unreleased)", ahead: m ? m[1].slice(1) : null };
}

function git(cwd, ...args) {
  return execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

/** Files under `dir` at `tag`, with their contents. */
function filesAt(repo, tag, dir) {
  const names = git(repo, "ls-tree", "-r", "--name-only", tag, "--", dir)
    .split("\n")
    .filter(Boolean);
  return names.map((name) => ({
    name: path.posix.relative(dir, name),
    content: git(repo, "show", `${tag}:${name}`),
  }));
}

/**
 * Copy the docs and diagrams of each tag into `out`, replacing what was
 * there: `out/<tag>/docs/*.md` and `out/<tag>/diagrams/*.svg`.
 */
export function extractArchive(repo, tags, out) {
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  for (const tag of tags) {
    for (const [from, to] of [
      ["website/src/content/docs", "docs"],
      ["website/src/diagrams", "diagrams"],
    ]) {
      for (const file of filesAt(repo, tag, from)) {
        const target = path.join(out, tag, to, file.name);
        mkdirSync(path.dirname(target), { recursive: true });
        writeFileSync(target, file.content);
      }
    }
  }
}
