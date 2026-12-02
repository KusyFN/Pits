// The images of a dashboard screenshot from public/screenshots/, which
// `just screenshots` takes from the mock dashboard: for each theme, a picture
// of the phone layout below 640 px and of the laptop layout above it. The
// .shot rules in global.css show the page's theme's one, and a lazy image that
// doesn't show isn't loaded. Screenshot.astro and the docs' Markdown pipeline
// (astro.config.mjs) both draw them with this.

// As the script takes them: 1280x800 and 390x700, at twice the pixels.
const LAPTOP = { width: 2560, height: 1600 };
const PHONE = { width: 780, height: 1400 };

const escape = (s) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/**
 * The light and the dark picture of screenshot `name`, as HTML. `url` turns a
 * site-absolute path into the address the page uses (the base path).
 */
export function screenshotPictures(name, alt, url) {
  return ["light", "dark"]
    .map((theme) => {
      const src = (suffix) => escape(url(`/screenshots/${name}${suffix}-${theme}.webp`));
      return (
        `<picture class="shot-${theme}">` +
        `<source media="(max-width: 639.98px)" srcset="${src("-phone")}" width="${PHONE.width}" height="${PHONE.height}">` +
        `<img src="${src("")}" alt="${escape(alt)}" width="${LAPTOP.width}" height="${LAPTOP.height}" loading="lazy" decoding="async">` +
        `</picture>`
      );
    })
    .join("");
}
