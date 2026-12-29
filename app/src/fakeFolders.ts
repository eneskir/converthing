/** Folders and names to look at their pages. Never part of the program. */
import type { Bridge } from "./bridge.ts";
import type { FolderRule, Folders, Format } from "./folders.ts";
import type { Proposal } from "./naming.ts";
import { lastPart } from "./path.ts";

const wait = (time: number) => new Promise((done) => setTimeout(done, time));
const format = (family: Format["family"], ending: string, offers: string, fits: string, suggested: string | null = null): Format => ({ family, ending, offers: offers.split(" "), fits: fits.split(" "), suggested, cleans: family !== "archive" });
const PICTURES = "jpg png webp pdf avif tif gif bmp ico";
const FORMATS: Format[] = [
  ..."jpg png webp heic avif gif tif bmp ico jxl jp2 dng tga dds exr hdr qoi pcx ppm xbm svg dxf dwg emf wmf stl obj ply glb gltf 3mf".split(" ").map((ending) => format("picture", ending, PICTURES.split(" ").filter((to) => to !== ending).join(" "), "jpg png webp avif", ending === "heic" ? "jpg" : null)),
  ..."mp3 m4a aac wav mid flac ogg wma aiff amr caf ape wv tta dsf mka ac3 dts au".split(" ").map((ending) => format("sound", ending, "mp3 wav flac m4a ogg", "mp3 m4a ogg", "mp3")),
  ..."mp4 mov mkv webm avi wmv mpg ts flv ogv mxf dv rm".split(" ").map((ending) => format("video", ending, "mp4 webm mov gif mp3", "mp4 webm", "mp4")),
  ..."pdf docx xlsx pptx doc xls ppt odt ods odp rtf epub mobi html csv tsv json xml yaml md txt url eml msg tnef mbox ics vcf gpx kml kmz geojson srt vtt ass sub sbv".split(" ").map((ending) => format("document", ending, "pdf docx md txt html", "pdf", "pdf")),
  ..."ai eps psd cdr procreate ase aco act gpl css ttf otf woff woff2".split(" ").map((ending) => format("design", ending, "pdf svg cdr ai eps png", "png", "pdf")),
  ..."zip 7z rar cbz cbr cb7 cbt tar gz bz2 xz".split(" ").map((ending) => format("archive", ending, "zip 7z tar", "")),
];

const home = "C:/Users/someone";
let all: Folders = new URLSearchParams(location.search).has("nofolders") ? { rules: [], states: [] } : {
  rules: [
    { id: 1, folder: `${home}/Downloads`, kinds: ["png", "webp"], to: "jpg", under: 2e6, untold: [], saveIn: null, isNamed: true, isOn: true },
    { id: 2, folder: `${home}/Pictures/Camera`, kinds: ["heic"], to: "jpg", under: null, untold: ["place", "serial"], saveIn: "D:/Album", isNamed: false, isOn: true },
    { id: 3, folder: `${home}/Music/Recordings`, kinds: ["wav"], to: "mp3", under: null, untold: [], saveIn: null, isNamed: false, isOn: false },
  ],
  states: [
    { id: 1, made: 12, failed: [], here: 3, isWorking: false, isGone: false }, { id: 2, made: 140, failed: ["IMG_2207.heic"], here: 0, isWorking: false, isGone: false }, { id: 3, made: 1, failed: [], here: 0, isWorking: false, isGone: true },
  ],
};
let tell = () => {};

const NAMES: [RegExp, Proposal][] = [
  [/garden/, { name: "Blue Mill - AB-128 - 2026-03-14.pdf", source: "bill", texts: ["Blue Mill", "AB-128", "2026-03-14"] }],
  [/minutes|letter|docx/, { name: "Repair of the front window.docx", source: "heading", texts: ["Repair of the front window"] }],
  [/lake/, { name: "2026-05-01.jpg", source: "taken", texts: ["2026-05-01"] }],
  [/mp3|wav|flac/, { name: "Glass Band - Quiet Rain.mp3", source: "artistAndTitle", texts: ["Glass Band", "Quiet Rain"] }],
];

export const tends: Pick<Bridge, "names" | "leaveNames" | "rename" | "formats" | "folders" | "changeFolders" | "convertThere" | "stopThere" | "onTended"> = {
  async names(paths, say) {
    for (const path of paths) {
      await wait(150);
      say({ path, proposal: NAMES.find(([what]) => what.test(path))?.[1] ?? null });
    }
  },
  leaveNames: async () => undefined,
  async rename(files) {
    await wait(300);
    return files.map(({ path, name }) => (name.startsWith("bad") ? { path, new: null, why: "another program is using the file" } : { path, new: path.slice(0, -lastPart(path).length) + name, why: null }));
  },
  formats: async () => FORMATS,
  folders: async () => all,
  async changeFolders(rules: FolderRule[]) {
    const states = rules.map(({ id }) => all.states.find((one) => one.id === id) ?? { id, made: 0, failed: [], here: 2, isWorking: false, isGone: false });
    return (all = { rules, states });
  },
  async convertThere(id) {
    const set = (change: object) => {
      all = { ...all, states: all.states.map((one) => (one.id === id ? { ...one, ...change } : one)) };
      tell();
    };
    const { here, made } = all.states.find((one) => one.id === id)!;
    for (let done = 0; done < here; done += 1) {
      set({ isWorking: true, here: here - done, made: made + done });
      await wait(900);
    }
    set({ isWorking: false, here: 0, made: made + here });
  },
  stopThere: async () => undefined,
  onTended(say) {
    tell = say;
    return () => { tell = () => {}; };
  },
};
