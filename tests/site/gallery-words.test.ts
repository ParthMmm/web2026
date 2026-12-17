import { expect, test } from "bun:test";

import { HTMLElement, Window } from "happy-dom";

import { showWords } from "../../src/lib/gallery";
import { builtSite, FIXTURE_GALLERY_URL } from "./built-site";

const MARKUP = `<script>alert("tide")</script><b>Low</b> tide`;

/** The built /photos/ page's larger view, in a DOM. */
const viewer = () => {
  const page = builtSite(FIXTURE_GALLERY_URL).pages.find(
    (built) => built.url === "/photos/"
  );

  if (page === undefined) {
    throw new Error("The build has no /photos/ page.");
  }

  const window = new Window();
  window.document.write(page.html);
  const dialog = window.document.querySelector(".viewer");

  if (dialog === null) {
    throw new Error("The photos page has no larger view.");
  }

  return dialog;
};

const part = (dialog: ReturnType<typeof viewer>, selector: string) => {
  const element = dialog.querySelector(selector);

  if (element === null) {
    throw new Error(`The larger view has no ${selector}.`);
  }

  if (!(element instanceof HTMLElement)) {
    throw new TypeError(`${selector} is not an HTML element.`);
  }

  return element;
};

test("the larger view shows a title and caption holding markup as text, never as elements", () => {
  const dialog = viewer();
  const title = part(dialog, ".photo-title");
  const caption = part(dialog, ".photo-caption");

  showWords(title, MARKUP);
  showWords(caption, `${MARKUP}\nThe ferry was late.`);

  expect(title.hidden).toBe(false);
  expect(title.textContent).toBe(MARKUP);
  expect(caption.textContent).toBe(`${MARKUP}\nThe ferry was late.`);
  expect(caption.innerHTML).toContain("&lt;script&gt;");
  expect(dialog.querySelectorAll("script, b")).toHaveLength(0);
});

test("the larger view hides a missing or blank title and caption, and the built page starts with both hidden", () => {
  const dialog = viewer();
  const title = part(dialog, ".photo-title");
  const caption = part(dialog, ".photo-caption");
  expect([title.hidden, caption.hidden]).toEqual([true, true]);

  showWords(title, "Alfama");
  showWords(title);
  showWords(caption, " \n ");

  expect([title.hidden, caption.hidden]).toEqual([true, true]);
  expect(title.textContent).toBe("");
});
