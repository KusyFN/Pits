/**
 * The section being read, as an index into `sections`: the last heading that
 * has reached the line under the sticky bars. That line is where a jump to a
 * heading leaves it (its scroll-margin-top), plus a little. At the end of the
 * page it is the last section, which may be too short to reach the line.
 */
export function readingIndex(sections: (HTMLElement | null)[]): number {
  let reading = 0;
  sections.forEach((section, i) => {
    if (!section) return;
    const line = parseFloat(getComputedStyle(section).scrollMarginTop) + 16;
    if (section.getBoundingClientRect().top <= line) reading = i;
  });
  const atBottom =
    window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 2;
  return atBottom && sections.length > 0 ? sections.length - 1 : reading;
}
