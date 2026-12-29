/** One drawing, 16 by 16. Lines are 1.5 wide and lie so that their outer edges meet whole dots. */
export interface Sign {
  /** The closed shape: empty, grey under the mouse, filled when it is chosen. */
  body?: string;
  /** Lines and spots on the body, which are cut out of it when it is filled. */
  lines?: string;
  spots?: string;
  /** A spot again, reaching under the outline of the empty body so that no seam shows. */
  under?: string;
  /** Lines that are only cut out, where they would stick out of the empty body. */
  cut?: string;
  /** Lines beside the body, or all there is. */
  beside?: string;
}

const WIDE = "M5 2.75h9.25v10.5H5A3.25 3.25 0 0 1 1.75 10V6A3.25 3.25 0 0 1 5 2.75z";
const PAGE = "M5.5 1.75h4.25l3.5 3.5v9H5.5a2.75 2.75 0 0 1-2.75-2.75v-7A2.75 2.75 0 0 1 5.5 1.75z";

export const SIGNS = {
  plus: { beside: "M7.75 2v11.5M2 7.75h11.5" },
  remove: { beside: "M3.25 3.25l9 9M12.25 3.25l-9 9" },
  back: { beside: "M6 4L2.25 7.75 6 11.5M2.25 7.75H14" },
  next: { beside: "M9.5 4l3.75 3.75L9.5 11.5M13.25 7.75H1.5" },
  area: { beside: "M2.75 5.75v-3h3M10.25 2.75h3v3M13.25 10.25v3h-3M5.75 13.25h-3v-3" },
  undo: { beside: "M6 2L2.25 5.75 6 9.5M2.25 5.75H10a3.75 3.75 0 0 1 0 7.5H7.5" },
  ok: { beside: "M2.5 7.75l3.75 3.75 7.5-7.5" },
  down: { beside: "M4.25 6.25L8 10l3.75-3.75" },
  drop: { beside: "M8 1.6V10M4.4 6.4L8 10l3.6-3.6M1.6 10v.8a3.6 3.6 0 0 0 3.6 3.6h9.2V10" },
  left: { body: "M8.75 8.25h5.5v6h-5.5z", beside: "M12 2.75H7.5A3.75 3.75 0 0 0 3.75 6.5v4.25M1.25 8.25l2.5 2.5 2.5-2.5" },
  right: { body: "M1.75 8.25h5.5v6h-5.5z", beside: "M4 2.75h4.5a3.75 3.75 0 0 1 3.75 3.75v4.25M9.75 8.25l2.5 2.5 2.5-2.5" },
  folder: { body: "M5 13.25h9.25V5H10L7.75 2.75H5A3.25 3.25 0 0 0 1.75 6v4A3.25 3.25 0 0 0 5 13.25z" },
  warn: { body: "M7.75 1.75l6.5 11.5H4.68a2 2 0 0 1-1.74-2.99z", lines: "M7.75 5.25v3.5", spots: "M7 9.75h1.5v1.5H7z" },
  lock: { body: "M5.25 7.25h7.5v6h-7.5a2 2 0 0 1-2-2v-2a2 2 0 0 1 2-2z", spots: "M7.25 9.25h1.5v2h-1.5z", beside: "M5.25 7.25V5a2.75 2.75 0 0 1 5.5 0v2.25" },
  eye: { body: "M1.75 8C3.5 4.75 5.6 3.25 8 3.25S12.5 4.75 14.25 8C12.5 11.25 10.4 12.75 8 12.75S3.5 11.25 1.75 8z", spots: "M8 6a2 2 0 1 1 0 4 2 2 0 0 1 0-4z" },
  picture: { body: WIDE, spots: "M7.5 7.5l2 2 1.25-1.25L13.5 11v1.5H5a2.5 2.5 0 0 1-1.77-.73zM10 5h2v2h-2z", under: "M7.5 7.5l2 2 1.25-1.25 3.5 3.5v1.5H5a3.25 3.25 0 0 1-2.3-.95z" },
  video: { body: WIDE, spots: "M6 5v6l5.25-3z" },
  sound: { body: "M4 14.25a2.25 2.25 0 1 1 0-4.5 2.25 2.25 0 0 1 0 4.5zM11.5 12.75a2.25 2.25 0 1 1 0-4.5 2.25 2.25 0 0 1 0 4.5z", beside: "M6.25 12V3.75l7.5-2v8.75" },
  design: { body: "M7.75 14.25L2.75 7.5l2.5-5.75h5l2.5 5.75z", lines: "M7.75 14V8", spots: "M7.75 5.5a1.75 1.75 0 1 1 0 3.5 1.75 1.75 0 0 1 0-3.5z", cut: "M7.75 16v-3" },
  archive: { body: "M1.75 2.75h12.5v3.5H1.75zM2.75 6.25h10.5v7H6a3.25 3.25 0 0 1-3.25-3.25z", lines: "M2 6.25h12M5.75 9h4.5", cut: "M0 6.25h16M0 6.5h2M14 6.5h2" },
  document: { body: PAGE, lines: "M5.5 7.75h5M5.5 10.75h3.5" },
  program: { body: "M5 1.75h9.25v12.5H5A3.25 3.25 0 0 1 1.75 11V5A3.25 3.25 0 0 1 5 1.75z", lines: "M2 5.75h12M4.5 7.75l2.25 2.25-2.25 2.25", cut: "M0 5.75h16" },
  unknown: { body: PAGE, lines: "M6.25 7a1.75 1.75 0 1 1 2.63 1.52A1.75 1.75 0 0 0 8 10.03", spots: "M7.25 11h1.5v1.5h-1.5z" },
} satisfies Record<string, Sign>;

export type Shape = keyof typeof SIGNS;

const WIDE_LARGE = "M7 4h14v16H7a4 4 0 0 1-4-4V8a4 4 0 0 1 4-4z";
const PAGE_LARGE = "M8 3h7l5 5v13H8a4 4 0 0 1-4-4V7a4 4 0 0 1 4-4z";

/** The kinds of files once more, 24 by 24 with lines of 2, as they stand in the list. */
export const LARGE: Partial<Record<Shape, Sign>> = {
  picture: { body: WIDE_LARGE, spots: "M11 12l3 3 2-2 4 4v2H7a3 3 0 0 1-2.12-.88zM15 7h3v3h-3z", under: "M11 12l3 3 2-2 5 5v2H7a4 4 0 0 1-2.83-1.17z" },
  video: { body: WIDE_LARGE, spots: "M9 7.5v9l8-4.5z" },
  sound: { body: "M6 21a3 3 0 1 1 0-6 3 3 0 0 1 0 6zM17 19a3 3 0 1 1 0-6 3 3 0 0 1 0 6z", beside: "M9 18V6l11-3v13" },
  design: { body: "M12 21L4 11l4-8h8l4 8z", lines: "M12 21v-9", spots: "M12 8a2.5 2.5 0 1 1 0 5 2.5 2.5 0 0 1 0-5z", cut: "M12 24v-4" },
  archive: { body: "M3 4h18v5H3zM4 9h16v11H8a4 4 0 0 1-4-4z", lines: "M3 9h18M9 14h6", cut: "M0 9h24M0 9.3h3M21 9.3h3" },
  document: { body: PAGE_LARGE, lines: "M8 12h8M8 16h5" },
  program: { body: "M7 3h14v18H7a4 4 0 0 1-4-4V7a4 4 0 0 1 4-4z", lines: "M3 8h18M7.5 11.5l3 3-3 3", cut: "M0 8h24" },
  unknown: { body: PAGE_LARGE, lines: "M9.5 10.5a2.5 2.5 0 1 1 3.75 2.17A2.5 2.5 0 0 0 12 15", spots: "M11 17h2v2h-2z" },
};
