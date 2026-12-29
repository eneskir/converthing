/** Stands in for the converter when the page is opened in a browser, to look at its states. Never part of the program. */
import { tends } from "./fakeFolders.ts";
import { hides, letter } from "./fakeHiding.ts";
import { reads } from "./fakeScan.ts";
import { stills } from "./fakeStills.ts";
import type { Asked, Bridge, CardNews, FileInfo, Measures, News, Past, Settings, Slip, What, Why } from "./bridge.ts";
import type { Told } from "./traces.ts";

const PICTURES = ["jpg", "png", "pdf", "webp", "avif", "gif", "tif", "bmp", "ico"];
const DRAWN = ["svg", "cdr", "dxf"];
const FITTED = ["jpg", "png", "webp", "avif", "gif"];
const SOUNDS = ["mp3", "m4a", "aac", "wav", "aiff", "flac", "ogg"];
/** The order of the converter. */
const OF_SOUNDS = ["mp3", "wav", "m4a", "txt", "srt", "png", "mp4", "flac", "ogg", "aac", "aiff", "jpg", "webp", "mov", "mkv", "webm", "avi"];
const STILLS = ["jpg", "png", "webp", "avif", "tif", "bmp"];
const VIDEOS = ["mp4", "mp3", "gif", "jpg", "mov", "mkv", "webm", "avi", ...SOUNDS.slice(1), ...STILLS.slice(1), "srt", "vtt", "txt"];

/** One of each further family: what it is and what it can become, in the order of the converter. */
const OTHERS: Record<string, [What["family"], string[]]> = {
  xlsx: ["document", ["pdf", "jpg", "png", "webp", "ods", "html", "csv", "tsv", "json", "xml", "yaml", "md"]],
  pptx: ["document", ["pdf", "jpg", "png", "odp", "md", "txt"]],
  csv: ["document", ["xlsx", "json", "html", "tsv", "xml", "yaml", "md"]],
  md: ["document", ["docx", "html", "txt", "xlsx", "csv", "odt", "rtf", "epub", "tsv", "json", "xml", "yaml"]],
  srt: ["document", ["vtt", "txt", "ass", "sub", "sbv"]],
  url: ["document", ["svg", "png", "pdf"]],
  ase: ["design", ["css", "aco", "pdf", "png", "act", "gpl"]],
  woff2: ["design", ["woff", "ttf", "otf", "pdf", "png"]],
  eml: ["document", ["pdf", "docx", "html", "txt", "md", "jpg", "png"]],
  ics: ["document", ["xlsx", "csv", "pdf", "docx", "html", "txt", "md"]],
  gpx: ["document", ["kml", "geojson", "xlsx", "csv", "kmz"]],
  cbz: ["archive", ["pdf", "zip", "7z", "folder"]],
  svg: ["picture", ["png", "pdf", "cdr", "jpg", "dxf", "webp"]],
  dxf: ["picture", ["pdf", "svg", "cdr", "png", "jpg"]],
  stl: ["picture", ["3mf", "obj", "glb", "png", "ply"]],
};

function what(ending: string): What | null {
  const of = (family: What["family"], offers: string[], fits: string[], usualWhenSmall: string | null, suggested: string | null = null): What => ({
    ending, family, isNamedRight: true, offers: offers.filter((offer) => offer !== ending), fits, usualWhenSmall, suggested, sizes: family === "picture" || ending === "psd" ? PICTURES.filter((one) => one !== "pdf" && one !== "ico") : [], hasPages: family === "picture" || ending === "pdf" || ending === "ai", canBeStraightened: family === "picture" && ending !== "pdf", isLocked: ending === "rar",
    parts: family === "sound" || family === "video" ? [ending, ...offers].filter((one) => [...SOUNDS, "mp4", "mov", "mkv", "webm", "avi", "gif", ...(family === "video" ? STILLS : [])].includes(one)) : [],
    recovers: ({ wav: ["flac", "aiff"], mov: ["mp4", "mkv"], bmp: ["png", "tif"] } as Record<string, string[]>)[ending] ?? [], cleans: [...PICTURES, "heic", "docx", "xlsx", ...SOUNDS, "mp4", "mov", "mkv"],
    hears: family === "sound" || family === "video" ? offers.filter((one) => ["txt", "srt", "vtt"].includes(one)) : [],
    lacking: ending === "pptx" ? ["PowerPoint", ["pdf", "jpg", "png"]] : null,
  });
  if (ending === "pdf") return of("document", ["cdr", "jpg", "png", "webp", "docx", "md", "txt"], ["pdf"], "pdf");
  if ([...PICTURES, "heic"].includes(ending)) return { ...of("picture", [...PICTURES.slice(0, 4), ...DRAWN, ...PICTURES.slice(4)], FITTED, ending === "png" ? "png" : "jpg", ending === "heic" ? "jpg" : null), draws: DRAWN, touches: [...PICTURES, ...DRAWN] };
  if (SOUNDS.includes(ending)) return of("sound", OF_SOUNDS, ["mp3", "m4a", "mp4", "ogg", "aac", "mov", "mkv", "webm", "avi"], "mp3");
  if (["mp4", "mov", "mkv"].includes(ending)) return { ...of("video", VIDEOS, ["mp4", "gif", "mov", "mkv", ...STILLS], "mp4", ending === "mp4" ? null : "mp4"), sizes: STILLS, stills: STILLS, moves: ["webp", "avif", "png"] };
  if (ending === "kpg") return { ...of("design", PICTURES, FITTED, "jpg", "jpg"), ending: "psd", isNamedRight: false };
  if (ending === "pgn") return { ...what("png")!, isNamedRight: false, offers: PICTURES, suggested: "png" };
  if (ending === "dat") return { ...of("document", ["cdr"], [], null, "docx"), ending: "docx", isNamedRight: false, offers: ["docx"] };
  if (ending === "") return { ...of("document", [], [], null, "pdf"), ending: "pdf", isNamedRight: false, offers: ["pdf", "jpg", "png", "cdr", "webp"] };
  if (ending === "ai") return of("design", ["cdr", "pdf", "svg", "jpg", "png", "dxf", "webp"], [], null, "cdr");
  if (ending === "txt") return { ...of("document", ["pdf", "docx", "html", "mp3", "md", "epub"], [], null), codes: ["qr", "bars", "matrix"] };
  if (ending === "srt") return { ...of("document", ["vtt", "txt", "ass"], [], null), mends: true };
  if (ending === "url") return of("document", ["svg", "png", "pdf"], [], null, "svg");
  if (ending === "recovery") return { ...of("archive", ["wav"], [], null, "wav"), cleans: [] };
  if (ending === "rar") return of("archive", ["folder", "zip", "7z"], [], null, "folder");
  if (ending === "docx") return of("document", ["pdf", "jpg", "png", "webp", "odt"], [], null, "pdf");
  const other = OTHERS[ending];
  if (other) return of(other[0], other[1], [], null);
  return null;
}

const SAMPLES: [string, string, number, Measures][] = [
  ["lake-morning", "heic", 2.4e6, { size: [4032, 3024], seconds: null }],
  ["poster", "kpg", 64e6, { size: [3508, 4961], seconds: null }],
  ["map", "pgn", 1.2e6, { size: [1200, 900], seconds: null }],
  ["boat-trip", "mov", 312e6, { size: [1920, 1080], seconds: 108, hasSubtitles: true, sounds: [{ language: "eng", title: "", channels: 6 }, { language: "tur", title: "", channels: 2 }, { language: "eng", title: "Commentary", channels: 2 }] }],
  ["evening-talk", "pptx", 9.2e6, { size: null, seconds: null }],
  ["boat-trip", "srt", 4e3, { size: null, seconds: null }],
  ["garden", "url", 60, { size: null, seconds: null }],
  ["shelf-number", "txt", 13, { size: null, seconds: null }],
  ["club-logo", "ai", 840e3, { size: null, seconds: null }],
  ["garden-plan", "pdf", 5.1e6, { size: null, seconds: null, isScanned: true }],
  ["secret-plan", "pdf", 1.1e6, { size: null, seconds: null }],
  ["concert", "wav", 5.6e6, { size: null, seconds: 64 }],
  ["concert.flac", "recovery", 12e3, { size: null, seconds: null }],
  ["interview", "m4a", 38e6, { size: null, seconds: 2480, hasSubtitles: false }],
  ["hills", "png", 8.4e6, { size: [2560, 1600], seconds: null }],
  ["a-rather-long-name-that-somebody-gave-to-the-minutes-of-the-meeting-of-december", "docx", 52e3, { size: null, seconds: null }],
  ["attachment", "dat", 5.2e6, { size: null, seconds: null }],
  ["scan-from-the-office", "", 1.9e6, { size: null, seconds: null }],
  ["contract-files", "rar", 18.7e6, { size: null, seconds: null }],
  ["backup", "xyz", 7e6, { size: null, seconds: null }],
  ["sales-figures", "xlsx", 240e3, { size: null, seconds: null }],
  ["addresses", "csv", 18e3, { size: null, seconds: null }],
  ["reading-notes", "md", 9e3, { size: null, seconds: null }],
  ["film-english", "srt", 72e3, { size: null, seconds: null }],
  ["recipe-page", "url", 120, { size: null, seconds: null }],
  ["brand-colours", "ase", 2e3, { size: null, seconds: null }],
  ["headline-font", "woff2", 31e3, { size: null, seconds: null }],
];

const lost = [
  { layer: "Shadow", what: "gradient mesh written as a picture" }, { layer: "Shadow", what: "opacity mask left out" },
  { layer: "Cut line", what: "spot colour CutContour written as a mix of other colours" }, { layer: "", what: "comment left out" },
];
/** What some of the samples tell. */
const TOLD: [RegExp, Told[]][] = [
  [/lake-morning|photo-/, [
    { trace: "place", group: "personal", value: "46.2022, 6.1457" }, { trace: "date", group: "personal", value: "2026:08:12 14:31:05" }, { trace: "author", group: "personal", value: "M. Holt" }, { trace: "serial", group: "personal", value: "042088173391" },
    { trace: "camera", group: "making", value: "Canon EOS R6, 35 mm" }, { trace: "program", group: "making", value: "Photoshop 27.1" }, { trace: "history", group: "making", value: "" }, { trace: "preview", group: "making", value: "" },
    { trace: "copyright", group: "content", value: "© 2026 M. Holt" }, { trace: "title", group: "content", value: "Lake in the morning" }, { trace: "keywords", group: "content", value: "lake, boat, fog" },
  ]],
  [/hills/, [
    { trace: "date", group: "personal", value: "2026:11:03 22:08:00" }, { trace: "program", group: "making", value: "Image maker" }, { trace: "aiLabel", group: "making", value: "C2PA" }, { trace: "prompt", group: "making", value: "green hills in the evening, wide, soft light, a small path that leads to the sea" }, { trace: "generation", group: "making", value: "Steps: 30, Size: 1024x1024" },
  ]],
  [/minutes-of/, [
    { trace: "author", group: "personal", value: "M. Holt, J. Brandt" }, { trace: "folders", group: "personal", value: "D:/Work/Minutes/2026.dotx" }, { trace: "program", group: "making", value: "Word 16" }, { trace: "comments", group: "content", value: "Is this the right day?" }, { trace: "changes", group: "content", value: "" },
  ]],
  [/boat-trip.mov/, [{ trace: "place", group: "personal", value: "+46.2022+006.1457/" }, { trace: "camera", group: "making", value: "Phone 12" }]],
];
let isStopped = false;
let settings: Settings = {
  watches: false, language: new URLSearchParams(location.search).get("language") as Settings["language"], theme: null, saveIn: null, untold: [], keptFor: null, edge: false, kept: 1_240_000_000, keptIn: "C:/Users/someone/Converthing/Originals", startup: null,
  folders: [{ path: "C:/Users/someone/Desktop", state: "fine" }, { path: "C:/Users/someone/Downloads", state: "fine" }, { path: "C:/Users/someone/OneDrive/Pictures", state: "cloud" }],
};
let past: Past[] = [
  { id: "2", old: "C:/Users/someone/Desktop/lake.heic", new: "C:/Users/someone/Desktop/lake.jpg", when: Date.now() - 6e5, losses: [] },
  { id: "1", old: "C:/Users/someone/Downloads/talk.mov", new: "C:/Users/someone/Downloads/talk.mp4", when: Date.now() - 9e7, losses: [] },
];
let slips: Slip[] = [
  { old: "C:/Users/someone/Desktop/poster.psd", new: "C:/Users/someone/Desktop/poster.kpg", when: Date.now() - 3e5, meant: ["jpg"] },
  { old: "C:/Users/someone/Desktop/trip.mkv", new: "C:/Users/someone/Desktop/trip.mo4", when: Date.now() - 8e5, meant: ["mp4", "mov"] },
];
/** What opens the locked sample. */
const KEY = "lakeside";
const wait = (time: number) => new Promise((done) => setTimeout(done, time));
const folder = "C:/Users/someone/Pictures";
const many = Number(new URLSearchParams(location.search).get("many") ?? 0);
const paths = [...SAMPLES.map(([name, ending]) => `${folder}/${name}${ending && "."}${ending}`), ...Array.from({ length: many }, (_, place) => `${folder}/photo-${place}.heic`)];

function file(path: string): FileInfo {
  const all = path.slice(folder.length + 1);
  const dot = all.includes(".") ? all.lastIndexOf(".") : all.length;
  const [name, ending] = [all.slice(0, dot), all.slice(dot + 1)];
  return { path, name, ending, bytes: SAMPLES.find(([sample, kind]) => sample === name && kind === ending)?.[2] ?? 3e6, what: what(ending) };
}

const lostLayers = [{ layer: "Shadow", what: "gradient mesh written as a picture" }, { layer: "Cut line", what: "spot colour CutContour written as a mix of other colours" }];
const QUIET: CardNews = { isWorking: false, all: 0, done: 0, share: 0, now: null, made: 0, failed: [], changed: [], light: { files: [], under: 0 }, slips: [] };
const failure = (name: string, word: "disk" | "damaged") => ({ path: `${folder}/${name}`, why: { word, bytes: null, detail: "" }, again: word === "disk" });
/** The states of the small window, by the word after `?card=`. */
const CARDS: Record<string, CardNews> = {
  work: { ...QUIET, isWorking: true, all: 12, done: 5, share: 0.44, now: `${folder}/lake-morning.heic`, made: 5 },
  one: { ...QUIET, isWorking: true, all: 1, share: 0.3, now: `${folder}/a-film-with-a-name-that-is-far-longer-than-the-small-window-is-wide.mov` },
  failed: { ...QUIET, all: 12, done: 12, share: 1, made: 10, failed: [failure("holiday.mov", "disk"), failure("scan-04.heic", "damaged")] },
  many: { ...QUIET, all: 40, done: 40, share: 1, made: 20, failed: Array.from({ length: 20 }, (_, place) => failure(`scan-${place}.heic`, "disk")) },
  layers: { ...QUIET, all: 1, done: 1, share: 1, made: 1, changed: [{ path: `${folder}/club-logo.ai`, losses: lostLayers }] },
  light: { ...QUIET, all: 1, done: 1, share: 1, light: { files: [`${folder}/holiday.mov`], under: 25e6 } },
  lights: { ...QUIET, all: 3, done: 3, share: 1, light: { files: ["a", "b", "c"], under: 25e6 } },
  slip: { ...QUIET, slips: slips.slice(0, 1) },
  slips: { ...QUIET, slips },
};
const cardShown = new URLSearchParams(location.search).get("card");

export const fake: Bridge = {
  stills,
  isCard: cardShown !== null,
  isEdge: new URLSearchParams(location.search).has("edge"),
  edge: {
    endings: async () => ["jpg", "png", "pdf", "webp"],
    onCome(tell) { tell(); return () => undefined; },
    onDrag(tell) {
      const over = (event: PointerEvent) => tell({ x: event.clientX, y: event.clientY }, false);
      addEventListener("pointermove", over);
      return () => removeEventListener("pointermove", over);
    },
    drop: async () => undefined,
  },
  card: {
    news: async () => CARDS[cardShown!]!,
    onNews: () => () => undefined,
    fit: async () => undefined, stop: async () => undefined, again: async () => undefined, reveal: async () => undefined, open: async () => undefined, close: async () => undefined,
  },
  files: async (asked) => asked.map(file),
  measures: async (path) => SAMPLES.find(([name, ending]) => path.endsWith(`/${name}${ending && `.${ending}`}`))?.[3] ?? { size: [4032, 3024], seconds: null },
  look: async (path, longest) => ({ measures: await fake.measures(path), picture: await fake.preview(path, longest) }),
  async preview(path, longest) {
    if (!/heic|png|pgn|kpg|mov/.test(path)) return null;
    const height = path.endsWith(".mov") ? longest * 9 / 16 : longest * 0.75;
    const canvas = new OffscreenCanvas(longest, height);
    const context = canvas.getContext("2d")!;
    const sky = context.createLinearGradient(0, 0, 0, height);
    const tone = path.length * 37 % 360;
    sky.addColorStop(0, `hsl(${tone} 35% 72%)`);
    sky.addColorStop(1, `hsl(${tone} 40% 30%)`);
    context.fillStyle = sky;
    context.fillRect(0, 0, longest, height);
    context.fillStyle = `hsl(${tone} 40% 88%)`;
    context.beginPath();
    context.arc(longest / 2, longest * 0.4, longest / 12, 0, 7);
    context.fill();
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async cleared(path, longest) {
    await wait(900);
    const canvas = new OffscreenCanvas(longest, longest * 0.75);
    const context = canvas.getContext("2d")!;
    context.fillStyle = `hsl(${path.length * 37 % 360} 40% 88%)`;
    context.beginPath();
    context.arc(longest / 2, longest * 0.4, longest / 12, 0, 7);
    context.fill();
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async drawn(_, look, longest) {
    await wait(300);
    const canvas = new OffscreenCanvas(longest, longest * 9 / 16);
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#121212";
    context.fillRect(0, 0, canvas.width, canvas.height);
    for (let column = 0; column < longest; column += 3) {
      const loud = (0.3 + 0.6 * Math.abs(Math.sin(column / 70))) * (0.6 + 0.4 * Math.sin(column * 1.7) ** 2);
      context.fillStyle = look === "map" ? "#f4642a" : "#ffe14d";
      if (look === "wave") context.fillRect(column, canvas.height * (1 - loud) / 2, 3, canvas.height * loud);
      else for (let tone = 1; tone < 24 * loud; tone += 1) context.fillRect(column, canvas.height - tone * 24, 3, 9);
    }
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async traces(path) {
    await wait(200);
    return TOLD.find(([names]) => names.test(path))?.[1] ?? [];
  },
  async compare({ original, longest }) {
    await wait(300);
    const drawn = async (paint: (context: OffscreenCanvasRenderingContext2D, image: ImageBitmap) => void) => {
      const image = await createImageBitmap(await (await fetch((await fake.preview(original, longest))!)).blob());
      const canvas = new OffscreenCanvas(image.width, image.height);
      paint(canvas.getContext("2d")!, image);
      return URL.createObjectURL(await canvas.convertToBlob());
    };
    const before = await drawn((context, image) => context.drawImage(image, 0, 0));
    const after = await drawn((context, image) => { context.filter = "contrast(0.96) blur(1.5px)"; context.drawImage(image, 0, 0); });
    const difference = await drawn((context, { width, height }) => {
      context.fillStyle = "#808080";
      context.fillRect(0, 0, width, height);
      context.strokeStyle = "#c08a60";
      context.lineWidth = 6;
      context.beginPath();
      context.arc(width / 2, width * 0.4, width / 12, 0, 7);
      context.stroke();
    });
    return { size: [4032, 3024], most: 19, share: 0.42, isScaled: false, stronger: 8, before, after, difference };
  },
  loudness: async () => Array.from({ length: 96 }, (_, bar) => Math.min(1, 0.08 + Math.abs(Math.sin(bar / 9) * Math.sin(bar * 1.7 + 1)))),
  async standing(_, longest) {
    await wait(300);
    const canvas = new OffscreenCanvas(longest, longest * 9 / 16);
    const context = canvas.getContext("2d")!;
    const step = longest / 112;
    context.fillStyle = "#202020";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.fillStyle = "#dcdcdc";
    for (let bar = 0; bar < 96; bar += 1) {
      const high = canvas.height * (0.03 + 0.35 * Math.abs(Math.sin(bar / 9) * Math.sin(bar * 1.7 + 1)));
      context.beginPath();
      context.roundRect((bar + 8.25) * step, (canvas.height - high) / 2, step / 2, high, step / 4);
      context.fill();
    }
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async form(_, text, [width, height]) {
    const found = /(\d+)\s*x\s*(\d+)/.exec(text);
    if (!found) return null;
    const [wide, tall] = [Number(found[1]), Number(found[2])];
    const [across, down] = [Math.min(1, (wide / tall) * (height / width)), Math.min(1, (tall / wide) * (width / height))];
    const most = /(\d+)\s*K[Bo]/i.exec(text);
    return { size: [wide, tall], area: { left: (1 - across) / 2, top: (1 - down) / 3, width: across, height: down }, under: most ? Number(most[1]) * 1e3 : null, ending: /jpg/i.test(text) ? "jpg" : null };
  },
  async convert({ wishes, allUnder }: Asked, tell) {
    isStopped = false;
    const ends: News[] = [];
    const end = (news: News) => { ends.push(news); tell(news); };
    for (const [place, wish] of wishes.entries()) {
      for (let done = 0; done < 1 && !isStopped; done += 0.1) {
        tell({ is: "working", place, done });
        await wait(120);
      }
      const { bytes } = file(wish.path);
      const under = wish.under ?? allUnder;
      const named = (drawing?: { name: string }) => `${wish.path.slice(0, wish.path.lastIndexOf("."))}${drawing?.name ? ` (${drawing.name})` : ""}.${wish.to}`;
      if (isStopped) end({ is: "stopped", place });
      else if (under !== null && under < 1e6 && wish.path.endsWith("mov")) end({ is: "failed", place, why: { word: "tooSmall", bytes: 1.4e6, detail: "" } });
      else if (what(file(wish.path).ending)?.isLocked && wish.password !== KEY) end({ is: "failed", place, why: { word: wish.password === undefined ? "lockedArchive" : "wrongPassword", bytes: null, detail: "" } });
      else end({ is: "done", place, output: named(wish.looks[0]), also: wish.looks[1] ? { output: named(wish.looks[1]), bytes: bytes * 0.2 } : null, recovery: wish.recovery ? { output: `${named()}.recovery`, bytes: 12e3 } : null, canCompare: ["jpg", "png", "webp", "avif", "mp4", "mov", "mkv"].includes(wish.to ?? "") && !SOUNDS.includes(file(wish.path).ending), bytes: Math.min(under ?? bytes, bytes * 0.8), layers: 4, losses: wish.to === "cdr" ? lost.map((loss) => (wish.without.includes(loss.layer) ? { ...loss, what: "left out as asked" } : loss)) : [] });
    }
    return ends;
  },
  async pages(path) {
    await wait(120);
    if (path.includes("secret")) throw { word: "locked", bytes: null, detail: "" } satisfies Why;
    return path.includes("garden") ? Number(new URLSearchParams(location.search).get("pages") ?? 4) : 1;
  },
  async leaf(path, number, longest) {
    await wait(60);
    if (longest > 1000 && number === 0 && path.endsWith("pdf")) return letter(longest);
    if (/heic|png|mov/.test(path)) return (await fake.preview(path, longest))!;
    const [width, height] = number % 3 === 2 ? [longest, longest * 0.707] : [longest * 0.707, longest];
    const canvas = new OffscreenCanvas(width, height);
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#fff";
    context.fillRect(0, 0, width, height);
    context.fillStyle = "#222";
    context.font = "bold 22px sans-serif";
    context.fillText(`${number + 1}`, 24, 44);
    for (let line = 0; 60 + line * 9 < height - 24; line += 1) context.fillRect(24, 60 + line * 9, (width - 48) * (0.7 + ((line * 7 + number) % 4) / 13), 2);
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async straightLeaf(path, _, longest) {
    await wait(900);
    if (!path.includes("hills")) return null;
    const canvas = new OffscreenCanvas(longest * 0.707, longest);
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#e9e6df";
    context.fillRect(0, 0, canvas.width, longest);
    context.fillStyle = "#333";
    for (let line = 0; line < 20; line += 1) context.fillRect(24, 40 + line * 9, canvas.width - 48 - (line % 5) * 12, 2);
    return URL.createObjectURL(await canvas.convertToBlob());
  },
  async bind({ pages, ending, name, under }, tell) {
    isStopped = false;
    for (let done = 0; done < 1 && !isStopped; done += 0.05) {
      tell({ is: "working", place: 0, done });
      await wait(80);
    }
    if (isStopped) return { is: "stopped", place: 0 };
    if (name === "bad") return { is: "failed", place: pages.length - 1, why: { word: "damaged", bytes: null, detail: "" } };
    return { is: "done", place: 0, output: `${folder}/${name}.${ending}`, also: null, bytes: under ?? 7.4e6, layers: 0, losses: [
      { layer: "", what: "the files have different print profiles, so CMYK colours may look different" }, { layer: "garden-plan.pdf", what: "scripts in it are not there" }] };
  },
  async show({ pictures, name, under }, tell) {
    isStopped = false;
    for (let done = 0; done < 1 && !isStopped; done += 0.05) {
      tell({ is: "working", place: 0, done });
      await wait(80);
    }
    if (isStopped) return { is: "stopped", place: 0 };
    if (name === "bad") return { is: "failed", place: pictures.length - 1, why: { word: "damaged", bytes: null, detail: "" } };
    return { is: "done", place: 0, output: `${folder}/${name}.mp4`, also: null, bytes: under ?? 9.1e6, layers: 0, losses: [{ layer: "", what: "the picture is smaller now: 1440 x 1080 dots" }] };
  },
  ...hides,
  ...reads,
  ...tends,
  async hide({ places, name }, tell) {
    isStopped = false;
    for (let done = 0; done < 1 && !isStopped; done += 0.05) {
      tell({ is: "working", place: 0, done });
      await wait(80);
    }
    console.info("hidden", places.length);
    if (isStopped) return { is: "stopped", place: 0 };
    return { is: "done", place: 0, output: `${folder}/${name}.pdf`, also: null, bytes: 1.2e6, layers: 0, losses: [] };
  },
  stop: async () => { isStopped = true; },
  chooseFiles: async () => paths.filter((path) => path.includes(new URLSearchParams(location.search).get("only") ?? "")).slice(0, Number(new URLSearchParams(location.search).get("first") ?? paths.length)),
  beside: async () => [`${folder}/boat-trip.en.srt`, `${folder}/boat-trip.srt`],
  line: async () => "Karşı kıyı göründü.",
  // Only looks like a code: the real one is the converter's.
  voices: async () => [{ name: "Microsoft Tolga", language: "tr-TR" }, { name: "Microsoft David", language: "en-US" }, { name: "Microsoft Hazel", language: "en-GB" }],
  cares: async () => ["fast", "accurate"],
  async code(_, sort) {
    if (sort === "bars") {
      const bars = Array.from({ length: 95 }, (_, at) => at).filter((at) => at < 3 || at > 91 || (at * 7 + at * at) % 5 < 2).map((at) => `M${at + 11} 8h1v60h-1z`).join("");
      return { link: "", picture: URL.createObjectURL(new Blob([`<svg xmlns="http://www.w3.org/2000/svg" width="468" height="304" viewBox="0 0 117 76"><rect width="117" height="76" fill="#fff"/><path fill="#191919" d="${bars}"/></svg>`], { type: "image/svg+xml" })) };
    }
    const corner = (x: number, y: number) => `M${x} ${y}h7v7h-7zM${x + 1} ${y + 1}v5h5v-5zM${x + 2} ${y + 2}h3v3h-3z`;
    const dots = Array.from({ length: 625 }, (_, at) => [at % 25, Math.floor(at / 25)] as const)
      .filter(([x, y]) => !((x < 8 || x > 16) && y < 8) && !(x < 8 && y > 16) && (x * 7 + y * 13 + x * y) % 5 < 2)
      .map(([x, y]) => `M${x + 4} ${y + 4}h1v1h-1z`).join("");
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="330" height="330" viewBox="0 0 33 33" shape-rendering="crispEdges"><rect width="33" height="33" fill="#fff"/><path fill="#191919" d="${corner(4, 4)}${corner(22, 4)}${corner(4, 22)}${dots}"/></svg>`;
    return { link: "https://example.org/garden", picture: URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" })) };
  },
  chooseFolder: async () => "D:/Results of this week",
  reveal: async (asked) => console.info("shown", asked),
  settings: async () => settings,
  about: async () => ({ version: "1.0.0", notices: "Converthing\n\nThis program is free software under the GNU General Public License, version 3 or later.\n\n" + "  a part 1.0.0 (MIT), https://example.org/part\n".repeat(60) }),
  changeSettings: async (wanted) => (settings = wanted),
  history: async () => past,
  async undo(id) {
    if (id === "1") throw new Error("a file with the old name is there");
    past = past.filter((one) => one.id !== id);
  },
  slips: async () => slips,
  async mend(path, ending) {
    await wait(600);
    if (ending === "mov") throw new Error("a file with this name is there");
    slips = slips.filter((slip) => slip.new !== path);
  },
  leave: async (path) => { slips = slips.filter((slip) => slip.new !== path); },
  onChanged: () => () => undefined,
  onGiven: () => () => undefined,
  onDrop(over, drop) {
    const enter = (event: DragEvent) => { event.preventDefault(); over(event.type === "dragover"); };
    const take = (event: DragEvent) => { event.preventDefault(); drop(paths); };
    addEventListener("dragover", enter);
    addEventListener("dragleave", enter);
    addEventListener("drop", take);
    return () => { removeEventListener("dragover", enter); removeEventListener("dragleave", enter); removeEventListener("drop", take); };
  },
  minimize: () => undefined,
  maximize: () => undefined,
  onMaximized: () => () => undefined,
  close: () => undefined,
};
