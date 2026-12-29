// Works in the real window as somebody would, and tells what does not hold. The window stays hidden, with settings and
// originals of its own.
//   node app/tools/window.mjs <converthing.exe> <rename.exe> <folder for the pictures of the window>
// `rename.exe` is the example of the shell crate. Needs ffmpeg and python on the PATH.
import { spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { EOL, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const [program, renamer, pictures] = process.argv.slice(2);
if (!pictures) throw new Error("usage: node app/tools/window.mjs <converthing.exe> <rename.exe> <folder for the pictures>");
const REPOSITORY = fileURLToPath(new URL("../..", import.meta.url));
/** Long enough for a computer that is busy with other work. */
const PATIENCE = 600_000;
const base = mkdtempSync(join(tmpdir(), "converthing-window-"));
const [work, data] = [join(base, "work"), join(base, "data")];
[work, data, pictures].forEach((folder) => mkdirSync(folder, { recursive: true }));

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
let isFine = true;
const check = (holds, what) => {
  isFine &&= Boolean(holds);
  console.log(`[${holds ? "pass" : "FAIL"}] ${what}`);
};
const run = (name, ...words) => {
  const { status, stdout, stderr } = spawnSync(name, words, { encoding: "utf8", maxBuffer: 1 << 26 });
  if (status !== 0) throw new Error(`${name} ${words.join(" ")}: ${stderr}`);
  return stdout;
};
const make = (name, ...words) => (run("ffmpeg", "-v", "error", "-y", ...words, join(work, name)), join(work, name));
const kindOf = (path) => run("ffprobe", "-v", "error", "-show_entries", "stream=codec_name,width,height", "-of", "csv=p=0", path).trim();

async function connect(port) {
  let page;
  for (let tries = 0; !page && tries < 200; tries += 1) {
    page = await fetch(`http://127.0.0.1:${port}/json/list`).then((answer) => answer.json(), () => []).then((all) => all.find((one) => one.type === "page"));
    if (!page) await sleep(50);
  }
  if (!page) throw new Error("the window did not open");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((done) => socket.addEventListener("open", done, { once: true }));
  const waiting = new Map();
  socket.addEventListener("message", ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    waiting.get(id)?.(error ? { error } : { result });
    waiting.delete(id);
  });
  socket.addEventListener("close", () => {
    waiting.forEach((done) => done({ error: { message: "the window is gone" } }));
    waiting.clear();
  });
  let last = 0;
  const send = async (method, params = {}) => {
    if (socket.readyState !== WebSocket.OPEN) throw new Error(`${method}: the window is gone`);
    const id = (last += 1);
    const { result, error } = await new Promise((done) => {
      waiting.set(id, done);
      socket.send(JSON.stringify({ id, method, params }));
    });
    if (error) throw new Error(`${method}: ${error.message}`);
    return result;
  };
  const ask = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  return { send, ask, close: () => socket.close() };
}

const freePort = () => new Promise((done) => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});

/** What the program and everything it started hold, in MB, as the task manager counts it. */
const memoryOf = (id) => Number(run("powershell", "-NoProfile", "-Command", `$all = Get-CimInstance Win32_Process; $ids = @(${id}); for ($i = 0; $i -lt $ids.Count; $i++) { $all | ? { $_.ParentProcessId -eq $ids[$i] } | % { $ids += $_.ProcessId } }; (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ? { $ids -contains $_.IDProcess } | Measure-Object WorkingSetPrivate -Sum).Sum`)) / 1e6;

const start = (words, port) => spawn(program, ["--hidden", "--data-dir", data, ...words], { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` }, stdio: "ignore" });

/** Starts the program with these words, or has the one that runs make its window again. */
async function open(running, words = [], first = ".start h1") {
  const port = running?.port ?? (await freePort());
  const started = performance.now();
  // Without words the program is expected to make a window by itself.
  const child = words && start(words, port);
  const { send, ask, close } = await connect(port);
  const program_ = running?.child ?? child;
  const until = async (expression, what, patience = PATIENCE) => {
    let reason = "";
    for (const end = Date.now() + patience; Date.now() < end; await sleep(50)) {
      if (await ask(`Boolean(${expression})`).catch((error) => void (reason = error.message))) return true;
    }
    throw new Error(`waited in vain for ${what} ${reason}: ${await ask("document.body.innerText")}`);
  };
  await until(`document.querySelector(${JSON.stringify(first)})`, "the first page", 60_000);
  const seconds = (performance.now() - started) / 1000;
  // The page listens for files a moment after it is drawn.
  await sleep(500);
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  const press = (selector, place = 0) => ask(`document.querySelectorAll(${JSON.stringify(selector)})[${place}].click()`);
  const drop = (paths) => ask(`window.__TAURI_INTERNALS__.invoke("plugin:event|emit_to", { target: { kind: "Webview", label: "main" }, event: "tauri://drag-drop", payload: { type: "drop", paths: ${JSON.stringify(paths)}, position: { x: 1, y: 1 } } })`);
  const key = async (name, code) => {
    for (const type of ["keyDown", "keyUp"]) await send("Input.dispatchKeyEvent", { type, key: name, code: name, windowsVirtualKeyCode: code, ...(name === "Enter" && type === "keyDown" ? { text: "\r" } : {}) });
    await sleep(60);
  };
  const type = (text) => send("Input.insertText", { text });
  const picture = async (name) => {
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(pictures, `${name}.png`), Buffer.from(data, "base64"));
  };
  const end = async () => {
    close();
    spawnSync("taskkill", ["/PID", String(program_.pid), "/T", "/F"]);
    await sleep(500);
  };
  /** Pulls with the mouse from one place to another. */
  const pull = async ([x, y], [toX, toY]) => {
    const mouse = (type, x, y, buttons) => send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
    await mouse("mousePressed", x, y, 1);
    await mouse("mouseMoved", (x + toX) / 2, (y + toY) / 2, 1);
    await mouse("mouseMoved", toX, toY, 1);
    await mouse("mouseReleased", toX, toY, 0);
  };
  return { child: program_, port, seconds, close, send, ask, until, press, pull, drop, key, type, picture, end };
}

/** With its index: Windows draws no page of a file without one. */
/** A PDF of one page that is a picture, A4. */
function scanOf(jpeg, wide, high) {
  const draw = "q 595 0 0 842 0 0 cm /P Do Q";
  const parts = [
    ["<</Type/Catalog/Pages 2 0 R>>"], ["<</Type/Pages/Kids[3 0 R]/Count 1>>"],
    ["<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</XObject<</P 5 0 R>>>>>>"],
    [`<</Length ${draw.length}>>`, Buffer.from(draw)],
    [`<</Type/XObject/Subtype/Image/Width ${wide}/Height ${high}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode/Length ${jpeg.length}>>`, jpeg],
  ];
  const [pieces, places] = [[Buffer.from("%PDF-1.4\n")], []];
  const length = () => pieces.reduce((sum, piece) => sum + piece.length, 0);
  for (const [at, [words, stream]] of parts.entries()) {
    places.push(length());
    pieces.push(Buffer.from(`${at + 1} 0 obj${words}`), ...(stream ? [Buffer.from("stream\n"), stream, Buffer.from("\nendstream")] : []), Buffer.from("\nendobj\n"));
  }
  const start = length();
  const table = places.map((place) => `${String(place).padStart(10, "0")} 00000 n \n`).join("");
  pieces.push(Buffer.from(`xref\n0 6\n0000000000 65535 f \n${table}trailer<</Size 6/Root 1 0 R>>\nstartxref\n${start}\n%%EOF\n`));
  return Buffer.concat(pieces);
}

function pdf(objects) {
  let file = "%PDF-1.6\n";
  const places = objects.map((object, place) => {
    const begin = file.length;
    file += `${place + 1} 0 obj ${object} endobj\n`;
    return `${String(begin).padStart(10, "0")} 00000 n \n`;
  });
  return `${file}xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${places.join("")}trailer <</Size ${objects.length + 1}/Root 1 0 R>>\nstartxref\n${file.length}\n%%EOF\n`;
}

const twoPages = () => pdf([
  "<</Type/Catalog/Pages 2 0 R>>",
  "<</Type/Pages/Kids [3 0 R 4 0 R]/Count 2/MediaBox [0 0 200 100]>>",
  ...[5, 6].map((content) => `<</Type/Page/Parent 2 0 R/Contents ${content} 0 R/Resources <<>> >>`),
  ...["1 0 0", "0 0 1"].map((colour) => `<</Length 25>> stream\n${colour} rg 10 10 50 50 re f\nendstream`),
]);

/** A PDF of two layers; the colour of the second one is lost in a CorelDRAW drawing. */
function layered() {
  const content = "/OC /A BDC 1 0 0 rg 10 10 50 50 re f EMC /OC /B BDC /S cs 1 scn 80 10 50 50 re f EMC";
  return pdf([
    "<</Type/Catalog/Pages 2 0 R/OCProperties <</OCGs [5 0 R 6 0 R]/D <<>> >> >>",
    "<</Type/Pages/Kids [3 0 R]/Count 1/MediaBox [0 0 200 100]>>",
    `<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources <</Properties <</A 5 0 R/B 6 0 R>>/ColorSpace
     <</S [/Separation /CutContour /DeviceCMYK <</FunctionType 2/Domain [0 1]/C0 [0 0 0 0]/C1 [0 1 0 0]/N 1>>]>> >> >>`,
    `<</Length ${content.length}>> stream\n${content}\nendstream`,
    "<</Type/OCG/Name (Art)>>",
    "<</Type/OCG/Name (Cut line)>>",
  ]);
}

const row = (name) => `[...document.querySelectorAll(".row")].find((one) => one.querySelector(".stem").textContent === ${JSON.stringify(name)})`;

/** Whether a program that was started ends well by itself. */
const over = async (child) => {
  for (let left = 1200; left > 0 && child.exitCode === null; left -= 1) await sleep(50);
  return child.exitCode === 0;
};

let window;
/** Opens a file of the list, gives it a limit in the panel, and goes back to all files. */
async function limit(name, size) {
  await window.ask(`${row(name)}.click()`);
  await window.until("document.querySelector('.says > .act') && document.querySelector('.line .limit')", "the open file");
  await window.ask("[...document.querySelectorAll('.line .limit')].at(-1).focus()");
  await window.type(size);
  await window.key("Enter", 13);
  await window.press(".says > .act");
  await window.until("document.querySelector('.kind')", "all files again");
}

try {
  const still = ["-f", "lavfi", "-i", "testsrc2=size=1600x1200:rate=1", "-frames:v", "1"];
  const photo = join(work, "lake.heic");
  run("python", "-X", "utf8", "-c", "import pathlib, sys, numpy; sys.path.insert(0, sys.argv[1]); from heic_make import write_heic; y, x = numpy.mgrid[:900, :1200]; write_heic(pathlib.Path(sys.argv[2]), numpy.stack([x // 5, y // 4, (x + y) // 9], 2).astype(numpy.uint8))", join(REPOSITORY, "bench"), photo);
  const film = make("trip.mov", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=30", "-f", "lavfi", "-i", "sine=300:duration=30", "-pix_fmt", "yuv420p", "-b:v", "12M");
  const face = make("face.png", ...still);
  const broken = join(work, "broken.jpg");
  writeFileSync(broken, Buffer.concat([Buffer.from([0xff, 0xd8, 0xff, 0xe0]), Buffer.alloc(4000, 7)]));

  // One change made before by a new name, to be undone in the history.
  const renamed = make("note.png", ...still);
  const before = statSync(renamed).size;
  const watcher = spawn(renamer, [join(data, "originals"), "watch", "--any-hand", work], { stdio: ["pipe", "pipe", "ignore"] });
  let told = "";
  watcher.stdout.on("data", (text) => (told += text));
  const hear = async (word) => { for (let left = 600; left > 0 && !told.includes(word); left -= 1) await sleep(50); if (!told.includes(word)) throw new Error(`the watcher did not say ${word}: ${told}`); };
  await hear("ready");
  renameSync(renamed, join(work, "note.jpg"));
  await hear("converted");
  watcher.stdin.end();
  await hear("ended");

  // A name with a slip, heard before.
  const slip = make("poster.png", ...still);
  const wrong = join(work, "poster.kpg");
  renameSync(slip, wrong);
  writeFileSync(join(data, "slips.json"), JSON.stringify([{ old: slip, new: wrong, when: Date.now() }]));

  window = await open();
  console.log(`first page after ${window.seconds.toFixed(2)} s`);
  await window.picture("1-start");

  await window.drop([photo, film, broken]);
  await window.until("document.querySelectorAll('.row').length === 3", "three files");
  await window.until(`${row("lake")}.querySelector("img.picture")?.naturalWidth > 0`, "the picture of the photo");
  check(await window.ask(`${row("lake")}.textContent.includes("heic") && ${row("lake")}.querySelector(".ending:not(s)").textContent === "jpg"`), "the photo is known as HEIC, and JPG is proposed");

  // By keyboard alone: open the endings of the photo, choose JPG.
  await window.ask(`${row("lake")}.querySelector("button.ending").focus()`);
  await window.key("Enter", 13);
  await window.until("document.querySelector('.endings:popover-open')", "the endings");
  await window.picture("2-endings");
  await window.ask("document.querySelector('.endings:popover-open [data-ending=jpg]').focus()");
  await window.key("Enter", 13);
  check(await window.until(`${row("lake")}.querySelector(".ending:not(s)").textContent === "jpg"`, "JPG"), "the ending is chosen with the keyboard");
  await limit("trip", "8");
  await window.ask(`${row("broken")}.querySelector("button.ending").click(); ${row("broken")}.querySelector("[data-ending=png]").click()`);
  await window.picture("3-list");

  // Of several files the one that is open can go alone. The others wait for the button above.
  await window.ask(`${row("lake")}.querySelector(".picture").click()`);
  await window.until("document.querySelector('.out button.all')", "the button for all");
  await window.press(".go");
  await window.until(`${row("lake")}.querySelector(".weight b")`, "the one result");
  const went = await window.ask("[document.querySelectorAll('.row .weight b').length, document.querySelectorAll('.row .failed').length, document.querySelector('.out button.all').textContent.includes('2')].join()");
  check(went === "1,0,true" && existsSync(join(work, "lake.jpg")), `the open file goes alone (${went})`);
  await window.press(".out button.all");
  await window.until("document.querySelector('.row progress')", "the progress");
  await window.press(".says > .act");
  await window.picture("4-working");
  await window.until("!document.querySelector('.row progress') && document.querySelectorAll('.row .weight b').length >= 2", "the results");
  await window.picture("5-done");
  await window.ask("document.querySelector('.side .limit').focus()");
  await sleep(200);
  await window.ask("document.activeElement.blur()");
  await sleep(200);
  check(await window.ask("document.querySelectorAll('.row .weight b').length === 2"), "going through the shared limit without writing leaves the results");
  check(kindOf(join(work, "lake.jpg")).startsWith("mjpeg"), "the photo became a JPG");
  const small = readdirSync(work).filter((name) => name.startsWith("trip") && name !== "trip.mov").map((name) => statSync(join(work, name)).size);
  check(small.length === 1 && small[0] <= 8e6, `the video is under 8 MB (${small})`);
  check(await window.ask(`Boolean(${row("broken")}.querySelector(".failed"))`), "the damaged file is told");
  check(!existsSync(join(work, "broken.png")), "and leaves nothing behind");
  check(existsSync(photo) && existsSync(film), "the originals are there");

  // The same again: nothing is overwritten, and a stop leaves nothing half made.
  const kept = statSync(join(work, "lake.jpg")).mtimeMs;
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list");
  await window.press(".drop .act");
  check(await window.until("document.querySelectorAll('.row').length === 3 && document.querySelectorAll('.row .weight b').length === 2", "the list again"), "an emptied list comes back with its results");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list again");
  const names = readdirSync(work).length;
  await window.drop([film]);
  await window.until("document.querySelector('.look')", "the video");
  await window.until("document.querySelector('.line .limit')", "the size of the video");
  await window.ask("[...document.querySelectorAll('.line .limit')].at(-1).focus()");
  await window.type("5");
  await window.key("Enter", 13);
  await window.press(".go");
  await window.until("document.querySelector('progress')?.value > 0.05", "the work");
  await window.press(".go");
  await window.until("!document.querySelector('progress')", "the stop");
  await sleep(500);
  check(readdirSync(work).length === names, "a stop leaves nothing behind");
  check(statSync(join(work, "lake.jpg")).mtimeMs === kept, "an earlier result is as it was");
  await window.picture("6-one-video");

  // The history: the change made by a new name goes back, byte for byte.
  await window.press(".bar nav button", await window.ask("document.querySelectorAll('.bar nav button').length") - 2);
  await window.until("document.querySelectorAll('.past:not(.slips) li').length === 1", "the change in the history");
  await window.picture("7-history");
  check(await window.ask("Boolean(document.querySelector('.bar .dot')) && document.querySelector('.slips .wrong').textContent === 'kpg'"), "a wrong ending is told in the history and on its tab");
  await window.press(".past:not(.slips) .act", 1);
  await window.until("document.querySelector('.page') && !document.querySelector('.past:not(.slips) li')", "the undone change");
  check(existsSync(renamed) && statSync(renamed).size === before && !existsSync(join(work, "note.jpg")), "an undone change gives the old file back");

  await window.press(".slips .box");
  await window.until("!document.querySelector('.slips') && !document.querySelector('.bar .dot') && document.querySelectorAll('.past li').length === 1", "the mended name");
  check(kindOf(join(work, "poster.jpg")).startsWith("mjpeg") && !existsSync(wrong), "one click makes it what was meant");
  await window.press(".past .act", 1);
  await window.until("!document.querySelector('.past li')", "the original of the mended one");
  check(existsSync(slip) && !existsSync(join(work, "poster.jpg")), "and undone, it has its old name");
  renameSync(slip, wrong);
  await window.drop([wrong]);
  await window.until(row("poster"), "the file with the wrong ending");
  check(await window.ask(`${row("poster")}.querySelector("s.wrong").textContent === "kpg" && ${row("poster")}.querySelector(".ending.mark").textContent === "jpg"`), "a file with a wrong ending shows it, and what was meant is proposed");
  await window.picture("7-wrong-ending");

  // What a picture shows stays, and its background goes: first to be looked at, then in the file.
  if (process.env.CONVERTHING_SIGHT) {
    const jug = join(work, "jug.jpg");
    run("python", "-X", "utf8", "-c", "import sys; sys.path.insert(0, sys.argv[1]); from test_sight import jug; jug()[0].save(sys.argv[2], quality=95)", join(REPOSITORY, "bench"), jug);
    await window.press(".under .clear");
    await window.until("document.querySelector('.start')", "the empty list again");
    await window.drop([jug]);
    await window.until("document.querySelector('.line .enlarge')", "the fields for the background and for enlarging");
    await window.press(".line:has(+ .line .enlarge) .pick");
    await window.press(".endings:popover-open [data-ending=remove]");
    await window.until("document.querySelector('.seen[data-clear] img')?.naturalWidth === 640", "the picture without its background");
    await window.press(".enlarge button", 1);
    await window.picture("20-background");
    check(await window.ask("document.body.innerText.includes('1280 × 960')"), "the size it will have is told");
    await window.press(".go");
    await window.until("document.querySelector('.weight b, .says b') && !document.querySelector('progress') && [...document.querySelectorAll('button')].length", "the result");
    for (let left = 1200; left > 0 && !existsSync(join(work, "jug.png")); left -= 1) await sleep(50);
    const seen = run("python", "-X", "utf8", "-c", "import sys, PIL.Image as I; p = I.open(sys.argv[1]); print(*p.size, p.mode, p.getpixel((20, 20))[3], p.getpixel((640, 560))[3])", join(work, "jug.png")).trim();
    check(seen === "1280 960 RGBA 0 255", `the jug stands alone, twice as large (${seen})`);
    await window.picture("21-background-done");
  }

  // The edge of the screen is off until somebody wants it. Here only the switch is tried: the drag needs a real hand.
  await window.press(".bar nav button", await window.ask("document.querySelectorAll('.bar nav button').length") - 1);
  await window.until("document.querySelector('.settings')", "the settings");
  const edge = () => window.ask("window.__TAURI_INTERNALS__.invoke('settings').then(({ edge }) => edge)");
  const atEdge = "[...document.querySelectorAll('.settings .switch input')].at(-1)";
  const wasOff = !(await edge());
  await window.ask(`${atEdge}.click()`);
  await window.until("window.__TAURI_INTERNALS__.invoke('settings').then(({ edge }) => edge)", "the edge of the screen to be on");
  await window.ask(`${atEdge}.scrollIntoView({ block: "center" })`);
  await window.picture("22-edge");
  await window.ask(`${atEdge}.click()`);
  await sleep(500);
  check(wasOff && !(await edge()), "files at the edge of the screen are converted only while somebody wants that");
  await window.press(".bar nav button", 0);
  await window.until("document.querySelector('.under .clear')", "the list again");

  // Files that no program opens for their name get the right one in a copy.
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list again");
  const [strange, nameless] = [join(work, "attachment.dat"), join(work, "scan")];
  copyFileSync(wrong, strange);
  copyFileSync(wrong, nameless);
  await window.drop([strange, nameless]);
  await window.until("document.querySelectorAll('.row .ending.mark').length === 2", "the right endings");
  check(await window.ask(`[...document.querySelectorAll(".row .ending.mark")].every((one) => one.textContent === "png") && document.querySelectorAll(".row s.wrong").length === 1`), "files with a strange name or none are offered the right ending");
  await window.send("Emulation.setDeviceMetricsOverride", { width: 720, height: 480, deviceScaleFactor: 1, mobile: false });
  await sleep(300);
  check(await window.ask("[...document.querySelectorAll('.rows, .side')].every((one) => one.scrollWidth <= one.clientWidth)"), "nothing slides sideways in the smallest window");
  await window.picture("7-right-ending");
  await window.send("Emulation.clearDeviceMetricsOverride");
  await window.press(".go");
  await window.until("document.querySelectorAll('.row .weight b').length === 2", "the copies");
  check(["attachment.png", "scan.png"].every((name) => readFileSync(join(work, name)).equals(readFileSync(wrong))) && existsSync(strange) && existsSync(nameless), "and get it in a copy that is the same byte for byte");

  // Files get their names from what is in them, and the old ones come back from the history.
  const letters = join(base, "letters");
  mkdirSync(letters);
  const inLetters = (name) => join(letters, name);
  writeFileSync(inLetters("a1.md"), "# Repair of the front window\n\nIt closes again.\n");
  writeFileSync(inLetters("a2.md"), "# Order of 40 chairs\n\nThey come in May.\n");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list before the names");
  await window.drop([inLetters("a1.md"), inLetters("a2.md")]);
  await window.until("document.querySelector('[aria-describedby=names]')", "the way to the names");
  await window.press("[aria-describedby=names]");
  await window.until("document.querySelectorAll('.new-name.mark').length === 2 && !document.querySelector('.out .go').disabled", "the names");
  await window.ask("(() => { const field = document.querySelectorAll('.new-name input')[1]; field.focus(); field.select(); })()");
  await window.type("Chairs: 40");
  await window.picture("7-names");
  await window.press(".out .go");
  await window.until("!document.querySelector('.new-name') && document.querySelectorAll('.row').length === 2", "the renamed files");
  check(readdirSync(letters).sort().join() === "Chairs 40.md,Repair of the front window.md", "files get the names that were found in them or written instead");
  check(await window.ask(`Boolean(${row("Chairs 40")})`), "and the list knows them by those");
  const tab = async (place) => window.press(".bar nav button", place);
  await tab(2);
  await window.until("document.querySelectorAll('.past:not(.slips) li').length === 2", "the names in the history");
  await window.press(".past:not(.slips) li:first-child .act", 1);
  await window.until("document.querySelectorAll('.past:not(.slips) li').length === 1", "the name that went back");
  check(readdirSync(letters).length === 2 && ["a1.md", "a2.md"].filter((name) => existsSync(inLetters(name))).length === 1, "an old name comes back from there");

  // New files of a folder are converted by themselves, and those that were there before only when somebody asks.
  const inbox = join(base, "inbox");
  mkdirSync(inbox);
  const inInbox = (name) => join(inbox, name);
  copyFileSync(face, inInbox("old.png"));
  const command = (name, words = {}) => window.ask(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(name)}, ${JSON.stringify(words)})`);
  await command("change_folders", { rules: [{ id: 1, folder: inbox, kinds: [], to: null, under: null, untold: [], saveIn: null, isNamed: false, isOn: true }] });
  await tab(1);
  await window.until("document.querySelector('.formats:popover-open')", "the choice of formats");
  await window.picture("7-folder-formats");
  await window.ask("[...document.querySelectorAll('.formats label')].find((one) => one.textContent === 'PNG').querySelector('input').click()");
  await window.until("document.querySelector('.says .joined') && document.querySelector('.out .go')", "what the files become");
  await window.ask("document.querySelector('.formats').hidePopover(); [...document.querySelectorAll('.says .joined button')].find((one) => one.textContent === 'JPG').click()");
  await window.until("[...document.querySelectorAll('.says .joined [aria-pressed=true]')].some((one) => one.textContent === 'JPG')", "the chosen format");
  await sleep(1000);
  const comes = async (name) => { for (let left = 1200; left > 0 && !existsSync(inInbox(name)); left -= 1) await sleep(50); return existsSync(inInbox(name)); };
  copyFileSync(face, inInbox("new.png"));
  check((await comes("new.jpg")) && kindOf(inInbox("new.jpg")).startsWith("mjpeg") && !existsSync(inInbox("old.jpg")), "a new file of a folder is converted by itself, and one from before stays");
  await window.until("document.querySelector('.says [role=status]').textContent.startsWith('1 ')", "the count of the folder");
  await window.picture("7-folders");
  await window.press(".out .go");
  check(await comes("old.jpg"), "when somebody asks, that one is converted too");
  await window.until("!document.querySelector('.out .go')", "the end of the work in the folder");
  check(readdirSync(inbox).length === 4, "and nothing is converted twice");
  await window.press(".under .clear");
  await window.until("document.querySelector('.none-yet')", "no folder any more");

  // A scan is read, a word of it is written anew, and that is in the document.
  const paper = join(base, "paper");
  mkdirSync(paper);
  await tab(0);
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list before the scan");
  const sheetOfPaper = await window.ask(`(() => {
    const canvas = Object.assign(document.createElement("canvas"), { width: 2480, height: 3508 });
    const pen = canvas.getContext("2d");
    pen.fillStyle = "#fff"; pen.fillRect(0, 0, 2480, 3508); pen.fillStyle = "#111"; pen.font = "50px Arial";
    ["Thank you for your visit on 9 March. The sash on the left side", "has to be replaced, the glass can stay. The work takes two days,", "and we bring the new frame with us."].forEach((line, at) => pen.fillText(line, 300, 400 + at * 66));
    return canvas.toDataURL("image/jpeg", 0.9).split(",")[1];
  })()`);
  writeFileSync(join(paper, "letter.pdf"), scanOf(Buffer.from(sheetOfPaper, "base64"), 2480, 3508));
  await window.drop([join(paper, "letter.pdf")]);
  await window.until("[...document.querySelectorAll('.kinds .joined button')].map((one) => one.textContent).join() === 'PDF,DOCX,JPG,PNG'", "Word as the first choice for a scan");
  await window.ask("[...document.querySelectorAll('.kinds .joined button')][1].click()");
  await window.until("[...document.querySelectorAll('.read text')].some((one) => one.textContent === 'sash')", "the words of the scan");
  await window.ask("[...document.querySelectorAll('.read text')].find((one) => one.textContent === 'sash').dispatchEvent(new MouseEvent('click', { bubbles: true }))");
  await window.until("document.activeElement.closest('.editor') && document.querySelector('.piece img').style.width", "the word as it was scanned");
  await window.type("pane");
  await window.picture("7-scan");
  await window.press(".editor .plain");
  await window.until("[...document.querySelectorAll('.read text')].some((one) => one.textContent === 'pane')", "the word that was written");
  await window.ask("document.querySelector('.editor') && document.querySelector('.editor').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
  await window.press(".go");
  for (let left = 1200; left > 0 && !existsSync(join(paper, "letter.docx")); left -= 1) await sleep(50);
  const written = run("C:/Windows/System32/tar.exe", "-xOf", join(paper, "letter.docx"), "word/document.xml").replace(/<w:br[^>]*>/g, "|").replace(/<[^>]+>/g, "");
  check(written.includes("The pane on the left side") && !written.includes("sash"), "what somebody wrote for a word of a scan is in the document");
  check(written.includes("side|has to be"), "and its lines end where they did");

  // The settings are there again after a new start.
  await window.press(".bar nav button", await window.ask("document.querySelectorAll('.bar nav button').length") - 1);
  await window.until("document.querySelector('select')", "the settings");
  const speak = (language) => window.ask(`(() => { const list = document.querySelector("select"); list.value = "${language}"; list.dispatchEvent(new Event("change", { bubbles: true })); })()`);
  for (const [language, tag] of [["de", "de"], ["es", "es"], ["fr", "fr"], ["pt", "pt-BR"], ["zh", "zh-CN"]]) {
    await speak(language);
    await window.until(`document.documentElement.lang === "${tag}"`, tag);
    check(await window.ask("document.documentElement.scrollWidth <= innerWidth"), `${tag} fits`);
    await window.picture(`8-settings-${language}`);
  }
  await speak("tr");
  await window.until("document.documentElement.lang === 'tr'", "Turkish");
  await window.picture("8-settings");
  await window.press("[name=theme]", 2);
  await window.until("getComputedStyle(document.body).backgroundColor === 'rgb(25, 25, 25)'", "the dark look");
  await window.picture("8-settings-dark");
  await window.end();
  window = await open();
  check(await window.ask("document.documentElement.lang === 'tr'"), "the language is kept");
  check(await window.ask("matchMedia('(prefers-color-scheme: dark)').matches && getComputedStyle(document.body).backgroundColor === 'rgb(25, 25, 25)'"), "and so is the dark look");
  await window.picture("8-start-dark");
  console.log(`first page after ${window.seconds.toFixed(2)} s, the second time`);

  // A form, from one photo.
  await window.drop([face]);
  await window.until("document.querySelector('.crop i')", "the photo alone");
  await window.ask("document.querySelector('.line .limit').focus()");
  await window.type("Photo must be 600 x 600 pixels, JPG, at most 240 KB");
  await window.ask("document.activeElement.blur()");
  await window.until("document.querySelector('.crop:not([data-whole])')", "the box in the shape the rules ask for");
  check((await window.ask("[...document.querySelectorAll('.line .limit')].map((field) => field.value).join()")) === "600 × 600,240 KB", "the rules of a form fill in the size and the limit");
  await window.picture("9-form");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the photo for the form");
  await window.picture("10-form-done");
  const made = readdirSync(work).filter((name) => name.startsWith("face") && name !== "face.png");
  check(made.length === 1 && kindOf(join(work, made[0])) === "mjpeg,600,600" && statSync(join(work, made[0])).size <= 240_000, `the photo keeps the rules of the form (${made})`);
  // The box is pulled by hand, and the size follows.
  const [x, y] = await window.ask("(() => { const { x, y, width, height } = document.querySelector('.crop i:nth-child(2)').getBoundingClientRect(); return [x + width / 2, y + height / 2]; })()");
  await window.pull([x, y], [x - 100, y]);
  const pulled = (await window.ask("document.querySelector('.line .limit').value")).split(" × ").map(Number);
  check(pulled[0] < 600 && pulled[1] === 600, `an edge is pulled freely, and the size follows (${pulled.join(" x ")})`);
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the photo that was cut by hand");
  const byHand = readdirSync(work).filter((name) => name.startsWith("face") && name !== "face.png" && name !== made[0]);
  check(byHand.length === 1 && kindOf(join(work, byHand[0])) === `mjpeg,${pulled.join()}`, `and so does the file (${byHand})`);

  // A drawing with a layer that changes: the layer is named, and the drawing can be had without it.
  const drawing = join(work, "badge.pdf");
  writeFileSync(drawing, layered());
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the empty list again");
  await window.drop([drawing]);
  await window.until("document.querySelector('.kinds button')", "the drawing");
  check(await window.until("document.querySelector('.look img')?.naturalWidth === 1600", "the page of the drawing"), "a drawing shows its page");
  await window.ask("[...document.querySelectorAll('.kinds button')].find((one) => one.textContent === 'CDR').click()");
  await window.press(".go");
  await window.until("document.querySelector('.losses .changed')", "the changed layer");
  await window.press(".losses .link");
  await window.until("document.querySelector('.losses input')", "the layers");
  await window.picture("12-layers");
  check(await window.ask("document.querySelectorAll('.losses label').length === 1 && document.querySelector('.losses label').textContent.includes('Cut line')"), "the changed layer is named, the other one is not");
  await window.press(".losses input");
  await window.until("document.querySelector('.losses .again')", "the offer to go without it");
  await window.press(".losses .again");
  await window.until("document.querySelector('.losses .link:not(.changed)')", "the drawing without it");
  await window.press(".losses .link");
  await window.picture("13-layer-out");
  const [whole, rest] = ["badge.cdr", "badge (2).cdr"].map((name) => join(work, name));
  check(existsSync(whole) && existsSync(rest) && statSync(rest).size < statSync(whole).size, "the drawing is there with and without that layer");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list, empty once more");

  // Pages become pictures in a folder of their own, and pictures become a page.
  const [pages, sheet] = [join(work, "two.pdf"), make("sheet.png", ...still)];
  writeFileSync(pages, twoPages());
  await window.drop([pages]);
  await window.until("document.querySelector('.kinds button')", "the document");
  await window.ask("[...document.querySelectorAll('.kinds button')].find((one) => one.textContent === 'JPG').click()");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "its pages");
  await window.picture("14-pages");
  check(JSON.stringify(readdirSync(join(work, "two"))) === '["two-1.jpg","two-2.jpg"]' && kindOf(join(work, "two", "two-2.jpg")) === "mjpeg,833,417", "every page of a document is a picture");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the document");
  await window.drop([sheet]);
  await window.until("document.querySelector('.kinds button')", "the picture for a page");
  await window.ask("[...document.querySelectorAll('.kinds button')].find((one) => one.textContent === 'PDF').click()");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the page");
  await window.picture("15-paper");
  check(readFileSync(join(work, "sheet.pdf"), "latin1").startsWith("%PDF-"), "a picture becomes a page");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the picture");

  // What is in an archive comes into a folder, without anything being chosen.
  const packed = join(work, "packed.7z");
  mkdirSync(join(work, "in", "deep"), { recursive: true });
  writeFileSync(join(work, "in", "deep", "one.txt"), "one");
  writeFileSync(join(work, "in", "two.txt"), "two");
  run(join(process.env.SystemRoot, "System32", "tar.exe"), "-a", "-cf", packed, "-C", join(work, "in"), "deep", "two.txt");
  await window.drop([packed]);
  await window.until("document.querySelector('.kinds button')", "the archive");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "what was in the archive");
  await window.picture("15b-unpacked");
  check(readFileSync(join(work, "packed", "deep", "one.txt"), "utf8") === "one" && readFileSync(join(work, "packed", "two.txt"), "utf8") === "two", "an archive is unpacked into a folder");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the archive");

  // A sound is seen in both ways it can be drawn, and what has a tick is saved. A format from behind the button stays on it.
  const tone = make("tone.wav", "-f", "lavfi", "-i", "sine=frequency=440:duration=3");
  const further = (ending) => window.ask(`document.querySelector('.kinds .more').click(); document.querySelector('.kinds .endings [data-ending=${ending}]').click()`);
  const formats = () => window.ask("[document.querySelector('.kinds .more').textContent, document.querySelector('.kinds .joined').textContent].join()");
  await window.drop([tone]);
  await window.until("document.querySelector('.kinds .more')", "the sound");
  await further("flac");
  await window.until("document.querySelector('.kinds .more.mark')", "the format from behind the button");
  await window.ask("[...document.querySelectorAll('.kinds .joined button')].find((one) => one.textContent === 'MP3').click()");
  await window.until("document.querySelector('.kinds .joined [aria-pressed=true]')?.textContent === 'MP3'", "the format at hand");
  check((await formats()) === "FLAC,WAVMP3M4ATXT" && !(await window.ask("document.querySelector('.kinds .more.mark')")), "the last format from behind the button stays on it");
  await window.ask("[...document.querySelectorAll('.kinds .joined button')].find((one) => one.textContent === 'TXT').click()");
  check(await window.until("[...document.querySelectorAll('.line .pick.more')].some((one) => one.textContent === 'accurate' || one.textContent === 'özenli')", "how carefully speech is written down"), "a sound that becomes a text asks how carefully");
  await further("png");
  await window.until("[...document.querySelectorAll('.looks img')].filter((one) => one.naturalWidth === 1280).length === 2", "both pictures of the sound");
  const paint = `window.__TAURI_INTERNALS__.invoke("drawn", { path: ${JSON.stringify(tone)}, look: "map", longest: 1280 }).then(() => "drawn", String)`;
  const ends = await window.ask(`Promise.all([${paint}, ${paint}]).then((ends) => ends.sort().join())`);
  check(ends === "drawn,stopped", `a drawing that nobody waits for any more is given up (${ends})`);
  await window.press(".looks input");
  check(await window.until("document.querySelector('.go').disabled", "nothing to save"), "without a tick nothing is saved");
  await window.press(".looks input");
  await window.press(".looks input", 1);
  await window.until("document.querySelector('.go').textContent.includes('2')", "both to be saved");
  await window.press(".go");
  await window.until("document.querySelectorAll('.made b').length === 2 && !document.querySelector('progress')", "both pictures");
  await window.picture("15d-sound");
  const drawn = readdirSync(work).filter((name) => /^tone.*[.]png$/.test(name));
  check(drawn.length === 2 && drawn.every((name) => kindOf(join(work, name)) === "png,1920,1080"), `a sound is saved in both ways (${drawn})`);
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the sound");

  // A video gives one still, several, or a sheet of small ones.
  const wide = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=10", "-f", "lavfi", "-i", "sine=300:duration=10", "-pix_fmt", "yuv420p"];
  const clip = make("clip.mp4", ...wide);
  const format = async (ending) => {
    await window.until("document.querySelector('.kinds .joined button')", "the formats");
    await window.ask(`[...document.querySelectorAll(".kinds .joined button")].some((one) => one.textContent.toLowerCase() === "${ending}" && (one.click(), true)) || document.querySelector(".kinds .endings [data-ending=${ending}]").click()`);
  };
  /** Writes into a field of the panel, counted from the first one behind this. */
  const write = async (behind, place, text) => {
    await window.ask(`[...document.querySelectorAll(".side .limit")].filter((one) => document.querySelector(${JSON.stringify(behind)}).compareDocumentPosition(one) & 4)[${place}].focus()`);
    await sleep(100);
    await window.type(text);
    await window.key("Enter", 13);
  };
  /** Converts, and tells what is new in the folder. */
  const converted = async (what) => {
    const before = readdirSync(work);
    await window.until("!document.querySelector('.go').disabled", `a start for ${what}`);
    await window.press(".go");
    await window.until("document.querySelector('.made b') && !document.querySelector('progress')", what);
    return readdirSync(work).filter((name) => !before.includes(name));
  };
  const clear = async () => {
    await window.press(".under .clear");
    await window.until("document.querySelector('.start')", "the empty list");
  };
  await window.drop([clip]);
  await format("jpg");
  await window.until("document.querySelectorAll('.ways button').length === 3", "the ways to take stills");
  await window.until("[...document.querySelectorAll('.strip img')].filter((one) => one.naturalWidth > 0).length > 5", "the small pictures of the video");
  const large = () => window.ask("(() => { const [seen, field] = [document.querySelector('.now img'), document.createElement('canvas')]; [field.width, field.height] = [64, 36]; const brush = field.getContext('2d'); brush.drawImage(seen, 0, 0, 64, 36); return [...brush.getImageData(0, 0, 64, 36).data].join(); })()");
  await window.until("document.querySelector('.strip [role=slider]:not([hidden])')", "the best still");
  await sleep(300);
  const best = await large();
  await write(".ways", 0, "0:04");
  check(await window.until("document.querySelector('.strip [role=slider]').getAttribute('aria-valuenow') === '4'", "the time"), "a time that somebody writes moves the line on the video");
  let isNew = false;
  for (const end = Date.now() + 30_000; !isNew && Date.now() < end; await sleep(100)) isNew = (await large()) !== best;
  check(isNew, "and shows the picture of that time");
  await window.picture("15e-still");
  const one = await converted("the still");
  check(one.length === 1 && kindOf(join(work, one[0])) === "mjpeg,640,360", `a video gives one still (${one})`);
  await window.press(".ways button", 1);
  await window.until("document.querySelector('.leaves.stills')", "the several stills");
  await write(".ways", 0, "2");
  await window.until("document.querySelectorAll('.stills .leaf').length === 5 && [...document.querySelectorAll('.stills .leaf img')].filter((one) => one.naturalWidth > 0).length === 5", "five stills");
  await window.picture("15f-stills");
  const several = await converted("the stills");
  check(several.length === 1 && readdirSync(join(work, several[0])).length === 5, `one every two seconds gives five in a folder (${several})`);
  await window.press(".ways button", 2);
  await window.until("document.querySelector('.onpage img')?.naturalWidth > 0", "the sheet");
  const sheetSeen = () => window.ask("document.querySelector('.onpage img')?.src");
  const sheetBefore = await sheetSeen();
  await write(".ways", 0, "6");
  await window.until(`document.querySelector('.onpage img')?.naturalWidth > 0 && document.querySelector('.onpage img').src !== ${JSON.stringify(sheetBefore)}`, "the sheet of six");
  await window.picture("15g-sheet");
  const seen = await window.ask("[document.querySelector('.onpage img').naturalWidth, document.querySelector('.onpage img').naturalHeight].join()");
  const page = await converted("the sheet");
  check(page.length === 1 && kindOf(join(work, page[0])) === `mjpeg,${seen}`, `the sheet is the one that was seen (${page}, ${seen})`);
  await clear();

  // A sound becomes a video, and looks as it was shown.
  await window.drop([tone]);
  await format("mp4");
  await window.until("[...document.querySelectorAll('.now img, .show img, .look img, .side img')].some((one) => one.naturalWidth >= 640)", "what is seen while the sound plays");
  await window.picture("15h-sound-video");
  const played = await converted("the video of the sound");
  check(played.length === 1 && kindOf(join(work, played[0])).includes("h264,1920,1080") && kindOf(join(work, played[0])).includes("aac"), `a sound becomes a video (${played})`);
  await clear();

  // Three pictures become one video, two seconds each.
  const trio = [1, 2, 3].map((part) => make(`part ${part}.png`, "-f", "lavfi", "-i", `testsrc2=size=1200x800:rate=1:duration=${part + 1}`, "-update", "1"));
  await window.drop(trio);
  await window.until("document.querySelectorAll('.row').length === 3", "three pictures");
  await window.press(".side .box[aria-describedby='one-video']");
  await window.until("document.querySelectorAll('.leaves.shown .leaf').length === 3", "the pictures of the video");
  await window.ask("[...document.querySelectorAll('.side .limit')].at(0).focus()");
  await sleep(100);
  await window.type("2");
  await window.key("Enter", 13);
  await window.until("[...document.querySelectorAll('.leaves.shown .leaf img')].filter((one) => one.naturalWidth > 0).length === 3", "their pictures");
  await window.picture("15i-slides");
  const show = await converted("the one video");
  const lasts = show.length === 1 ? Number(run("ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", join(work, show[0]))) : 0;
  check(show.length === 1 && Math.abs(lasts - 6) < 0.1, `three pictures become one video of six seconds (${show}, ${lasts})`);
  await window.press(".says > .act");
  await window.until("document.querySelectorAll('.row').length === 3", "the list again");
  await clear();

  // Names and numbers of a letter are found, turned off and on, joined by a word and an area, and covered for good.
  const personal = join(work, "Maria Example.pdf");
  run("python", "-X", "utf8", "-c", "import sys, pymupdf; file = pymupdf.open(); page = file.new_page(width=595, height=842); [page.insert_text((62, y), text, fontsize=12) for y, text in ((90, 'Maria Example'), (126, 'maria@example.com'), (180, 'The blue door'), (240, 'Dear Maria Example,'))]; file.new_page(); file.save(sys.argv[1])", personal);
  await window.drop([personal]);
  await window.until("document.querySelector('.kinds button')", "the letter");
  await window.ask("[...document.querySelectorAll('.side .line .box')].find((one) => one.closest('.line').textContent.includes('Metin karart')).click()");
  await window.until("document.querySelectorAll('.leaf-large .hide[data-on]').length === 3 && document.querySelector('.leaf-large img').naturalWidth > 1000", "what was found in the letter");
  await window.press(".leaf-large .hide");
  check(await window.ask("document.querySelectorAll('.leaf-large .hide[data-on]').length === 2 && document.querySelector('.found input').indeterminate"), "one mark is turned off by itself");
  await window.press(".found input");
  await window.ask("document.querySelector('#also').focus()");
  await window.type("blue");
  await window.until("document.querySelectorAll('.leaf-large .hide[data-on]').length === 4", "the typed word");
  await window.key("Enter", 13);
  await window.until("document.querySelectorAll('.found').length === 2 && document.querySelector('#also').value === ''", "the word that was kept");
  await window.picture("15l-black-out");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the covered letter");
  await window.picture("15m-blacked-out");
  check(await window.ask("document.querySelector('.leaf-large').dataset.result === 'true'"), "the result is shown");
  const cover = join(work, "Belge (karartılmış).pdf");
  check(existsSync(cover), "a covered name does not stand in the name of the file");
  const left = run("python", "-X", "utf8", "-c", "import sys, pymupdf; file = pymupdf.open(sys.argv[1]); sight = file[0].get_pixmap(); print(file.page_count, len(file[0].get_text().strip()), sight.pixel(80, 86)[0], sight.pixel(300, 500)[0])", cover).toString().trim();
  check(left === "2 0 0 255", `the words are gone from it (${left})`);
  await window.press(".says > .act");
  await window.until("document.querySelector('.kinds button')", "the letter again");
  await clear();

  // Subtitles beside a video go into it, and out of it again.
  writeFileSync(join(work, "clip.srt"), "1\n00:00:01,000 --> 00:00:04,000\nIşık açık\n");
  await window.drop([clip]);
  await format("mkv");
  await window.until("document.querySelectorAll('.pick.subtitle + .endings button').length > 2", "the subtitles beside the video");
  await window.ask("[...document.querySelectorAll('.pick.subtitle + .endings button')].find((one) => one.dataset.ending.endsWith('clip.srt')).click()");
  check(await window.until("document.querySelector('.said')?.textContent === 'Işık açık'", "a line of them"), "a line of the subtitles is shown on the video");
  await window.picture("15j-subtitles");
  const titled = await converted("the video with subtitles");
  check(titled.length === 1 && kindOf(join(work, titled[0])).includes("subrip"), `the subtitles are in the video (${titled})`);
  await clear();
  await window.drop([join(work, titled[0])]);
  await format("srt");
  const out = await converted("the subtitles of the video");
  check(out.length === 1 && readFileSync(join(work, out[0]), "utf8").includes("Işık açık"), `and come out of it (${out})`);
  await clear();

  // What a voice of Windows says is written down again, by the program that listens.
  if (process.env.CONVERTHING_SPEECH) {
    writeFileSync(join(work, "said.txt"), "The harbour was quiet when the ships came home in the evening.");
    await window.drop([join(work, "said.txt")]);
    await format("wav");
    const [spoken] = await converted("the text that is read out");
    await clear();
    await window.drop([join(work, spoken)]);
    await format("srt");
    await window.until("document.querySelector('.endings [data-ending=fast]')", "how carefully speech is written down");
    await window.ask("document.querySelector('.endings [data-ending=fast]').click()");
    await window.picture("15k-speech");
    const heard = await converted("what was said");
    const text = readFileSync(join(work, heard[0]), "utf8").replace(/[^a-z]+/gi, " ");
    check(heard.length === 1 && text.includes("ships came home"), `what is said is written down (${heard}: ${text})`);
    await clear();
  }

  // A document becomes a PDF through the Office of this computer, of which nothing is seen.
  const minutes = join(work, "minutes.rtf");
  writeFileSync(minutes, "{" + String.fromCharCode(92) + "rtf1 The minutes}");
  await window.drop([minutes]);
  await window.until("document.querySelector('.kinds button')", "the document");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the PDF of the document");
  await window.picture("15c-document");
  check(readFileSync(join(work, "minutes.pdf"), "latin1").startsWith("%PDF-"), "a document becomes a PDF");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the document");

  // Pages of a document and a picture, arranged by keyboard, in one PDF.
  const secret = join(work, "secret.pdf");
  writeFileSync(secret, twoPages().replace("/Root 1 0 R", "/Root 1 0 R/Encrypt <</Filter/Standard/V 1/R 2/O <00>/U <00>/P -4>>"));
  await window.drop([pages, sheet, secret]);
  await window.until("document.querySelectorAll('.row').length === 3", "the files with pages");
  await window.press(".side .box[aria-describedby='one-pdf']");
  await window.until("document.querySelectorAll('.leaf').length === 3 && [...document.querySelectorAll('.leaf img')].filter((one) => one.naturalWidth > 0).length === 3", "the pages and their pictures");
  check(await window.ask("document.querySelector('.check').textContent.includes('secret.pdf')"), "a locked file is named, and the others go on");
  const order = () => window.ask("[...document.querySelectorAll('.leaf')].map((one) => one.getAttribute('aria-label')).join()");
  const inOrder = await order();
  await window.ask("document.querySelector('.leaf').focus()");
  await window.key("Home", 36);
  await window.press(".for-chosen .act", 1);
  await window.until("document.querySelector('.leaf .no.mark')", "the turned page");
  await window.ask("document.querySelector('.leaf').focus()");
  await window.send("Input.dispatchKeyEvent", { type: "keyDown", key: "ArrowRight", code: "ArrowRight", windowsVirtualKeyCode: 39, modifiers: 2 });
  await sleep(100);
  check((await order()) !== inOrder && (await window.ask("document.querySelectorAll('.leaf')[1].querySelector('.no').textContent.includes('90')")), "a page is turned and moved with the keyboard");
  await window.ask("document.querySelector('.field input').focus(); document.querySelector('.field input').select()");
  await window.type("all: of/it");
  await window.picture("16-book");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the one PDF");
  await window.picture("17-book-done");
  const bound = join(work, "all ofit.pdf");
  const shapes = await window.ask(`(async () => {
    const [ask, path] = [window.__TAURI_INTERNALS__.invoke, ${JSON.stringify(bound)}];
    const pages = Array.from({ length: await ask("pages", { path }) }, (_, number) => ask("leaf", { path, number, longest: 100 }));
    const pictures = await Promise.all((await Promise.all(pages)).map((bytes) => createImageBitmap(new Blob([bytes]))));
    return pictures.map(({ width, height }) => width + "x" + height).join();
  })()`);
  check(shapes === "100x50,50x100,100x75", `one PDF has all three pages, one of them turned (${shapes})`);
  await window.press(".says > .act");
  await window.until("document.querySelectorAll('.row').length === 3", "the list again");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the files of the book");

  // A photographed letter becomes a straight page whose words can be found.
  const letter = join(work, "letter.jpg");
  run("python", "-X", "utf8", "-c", "import sys; sys.path.insert(0, sys.argv[1]); from test_straight import A4, photo, seen, sheet; size = (2250, 3000); photo(sheet(), seen(A4, size, 20, 5, 4, 430), size, (165, 115, 70)).save(sys.argv[2], quality=92)", join(REPOSITORY, "bench"), letter);
  await window.drop([letter, pages]);
  await window.until("document.querySelectorAll('.row').length === 2", "the letter and a document");
  await window.press(".side .box[aria-describedby='one-pdf']");
  const shape = "(() => { const one = document.querySelector('.leaf img'); return one?.naturalWidth > 0 ? one.naturalHeight / one.naturalWidth : 0; })()";
  await window.until(`Math.abs(${shape} - 4 / 3) < 0.01`, "the photo as it lies");
  const asked = Date.now();
  await window.press(".tick input");
  await window.until(`Math.abs(${shape} - 297 / 210) < 0.015`, "the straight page");
  console.log(`the straight page is seen after ${((Date.now() - asked) / 1000).toFixed(1)} s`);
  await window.ask("document.querySelector('.leaf').focus()");
  await window.key("Home", 36);
  await window.until("document.querySelectorAll('.for-chosen .act').length === 4", "what can be done with the paper");
  await window.picture("17-straight");
  await window.press(".for-chosen .act", 2);
  await window.until(`Math.abs(${shape} - 4 / 3) < 0.01`, "the page left as it is");
  await window.press(".for-chosen .act", 2);
  await window.until(`Math.abs(${shape} - 297 / 210) < 0.015`, "the straight page again");
  await window.press(".tick input", 1);
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the PDF of the letter");
  await window.picture("17-straight-done");
  const letterFound = run("python", "-X", "utf8", "-c", "import sys, pymupdf; file = pymupdf.open(sys.argv[1]); print(file.page_count, round(file[0].rect.width), round(file[0].rect.height), len(file[0].search_for('caretaker')))", join(work, "letter.pdf")).toString().trim();
  check(letterFound === "3 595 842 1", `a photographed letter is a straight page that can be searched (${letterFound})`);
  await window.press(".says > .act");
  await window.until("document.querySelectorAll('.row').length === 2", "the list with the letter");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the letter");

  // What a photo tells beside what it shows: one thing is taken out, and all others stay.
  const told_of = (path) => run("python", "-X", "utf8", "-c", "import sys; from PIL import Image; tags = Image.open(sys.argv[1]).getexif(); print('author' if tags.get(0x013B) else '-', 'place' if tags.get_ifd(0x8825) else '-')", path).trim();
  const snap = join(work, "snap.jpg");
  run("python", "-X", "utf8", "-c", "import sys; from PIL import Image; tags = Image.Exif(); tags[0x013B] = 'Somebody'; tags.get_ifd(0x8825).update({1: 'N', 2: (46.0, 12.0, 8.0), 3: 'E', 4: (6.0, 8.0, 44.0)}); Image.effect_noise((2400, 1800), 90).convert('RGB').save(sys.argv[1], exif=tags, quality=95)", snap);
  const untouched = readFileSync(snap);
  await window.drop([snap]);
  await window.until("document.querySelector('.line .box[popovertarget]:enabled')", "what the photo tells");
  await window.press(".line .box[popovertarget]");
  await window.until("document.querySelectorAll('.traces:popover-open input').length >= 2", "the list of what it tells");
  check(await window.ask("[...document.querySelectorAll('.traces input')].every((one) => !one.checked) && document.querySelector('.go').disabled"), "nothing is chosen to be taken out before somebody does");
  await window.press(".traces input");
  await window.picture("19-traces");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the photo without its place");
  check(await window.ask("!document.querySelector('.traces:popover-open')"), "the list closes when the work begins");
  check(told_of(snap) === "author place" && told_of(join(work, "snap (2).jpg")) === "author -", `only what was chosen is gone (${told_of(join(work, "snap (2).jpg"))})`);
  check(readFileSync(snap).equals(untouched), "and the original is as it was");

  // The menu of the file explorer asks for the same list.
  await over(start(["--traces", snap], 0));
  await window.until("document.querySelectorAll('.traces:popover-open input').length >= 2", "the list, opened by itself");
  await window.ask("document.querySelector('.traces').hidePopover()");
  await window.until("!document.querySelector('.traces:popover-open')", "the list closed again");
  // Marked again after it was taken out once, the photo is ready to go again.
  for (const isOut of [false, true]) {
    await window.press(".traces input");
    await window.until(`document.querySelector('.traces input').checked === ${isOut}`, "the mark");
  }
  await window.until("document.querySelector('.go:enabled') && !document.querySelector('.made b')", "the photo, ready again");
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the photo without its place again");

  // A result is laid on its original.
  await window.press(".kinds .joined button", 1);
  await window.press(".go");
  await window.until("document.querySelector('.apart .joined') && !document.querySelector('progress')", "the comparison");
  await window.press(".apart .joined button", 1);
  await window.until("document.querySelector('.apart .seen > img')?.naturalWidth > 0", "the result beside the original");
  await window.press(".apart .joined button", 2);
  await window.until("document.querySelector('.apart small').textContent !== ''", "the difference");
  await window.picture("20-apart");
  await window.press(".apart .act");
  await window.until("document.querySelector('.apart .seen > img[data-exact]')?.naturalWidth > 0", "the difference dot by dot");
  await window.picture("20-apart-exact");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the photo");

  // Three seconds of a video.
  await window.drop([film]);
  await window.until("document.querySelector('.stretch .run img') && !document.querySelector('.stretch .run > span') && [...document.querySelectorAll('.stretch .run img')].every((one) => one.naturalWidth > 0)", "the strip of the video");
  for (const [place, second] of [[0, "0:05"], [1, "0:08"]]) {
    await window.ask(`document.querySelectorAll('.line .limit')[${place}].focus()`);
    await window.type(second);
    await window.key("Enter", 13);
  }
  await window.picture("21-stretch");
  const films = new Set(readdirSync(work));
  await window.press(".go");
  await window.until("document.querySelector('.made b') && !document.querySelector('progress')", "the part of the video");
  const part = readdirSync(work).find((name) => !films.has(name));
  const long = Number(run("ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", join(work, part)));
  check(Math.abs(long - 3) < 0.15, `three seconds of the video last ${long.toFixed(2)} s (${part})`);
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the video");

  // An ending is found by typing it; the small file beside the result gives the first one back, byte by byte.
  const song = make("song.wav", "-f", "lavfi", "-i", "sine=440:duration=4", "-c:a", "pcm_s24le", "-metadata", "title=Holiday");
  const first = readFileSync(song);
  await window.drop([song]);
  await window.until("document.querySelectorAll('.stretch .bars span').length > 20", "the bars of the sound");
  await window.press(".kinds .pick");
  await window.until("document.querySelector('.endings:popover-open input')", "the field to type in");
  await window.type("flac");
  await window.until("document.querySelectorAll('.endings:popover-open button').length === 1", "the one ending that is found");
  await window.key("Enter", 13);
  check(await window.ask("Boolean(document.querySelector('.endings:popover-open')) && document.activeElement.dataset.ending === 'flac'"), "Enter leads to what was found and does not choose it yet");
  await window.key("Enter", 13);
  await window.until("document.querySelector('.line .box[aria-pressed=false]')", "the offer of the way back");
  await window.press(".line .box[aria-pressed=false]");
  await window.picture("22-way-back");
  await window.press(".go");
  await window.until("document.querySelectorAll('.made b').length === 2 && !document.querySelector('progress')", "the FLAC and the small file");
  const small_ = join(work, "song.flac.recovery");
  check(statSync(small_).size < first.length / 4, `the small file has ${statSync(small_).size} bytes, the original ${first.length}`);
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the sound");
  renameSync(song, join(base, "song.wav"));
  await window.drop([small_]);
  await window.until("document.querySelector('.go:enabled')", "the small file in the list");
  await window.picture("23-back");
  await window.press(".go");
  await window.until("document.querySelector('.made b, .failed') && !document.querySelector('progress')", "the original again");
  check(existsSync(song) && readFileSync(song).equals(first), "with it the original is there again, byte by byte");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list without the small file");

  // Names as cameras write them, in capitals; one file becomes smaller and stays what it is.
  const [shot, taken] = ["DSC_1.JPG", "IMG_7.HEIC"].map((name) => join(work, name));
  copyFileSync(make("shot.jpg", ...still), shot);
  copyFileSync(photo, taken);
  const weight = statSync(shot).size;
  await window.drop([shot, taken]);
  await window.until("document.querySelectorAll('.row').length === 2", "the files of the camera");
  await limit("DSC_1", "60 KB");
  await window.press(".go");
  await window.until("document.querySelectorAll('.row .weight b, .row .failed').length === 2 && !document.querySelector('.row progress')", "both results");
  const less = join(work, "DSC_1 (2).jpg");
  check(existsSync(less) && kindOf(less).startsWith("mjpeg") && statSync(less).size <= 60_000 && statSync(shot).size === weight, "a JPG becomes a smaller JPG beside its original");
  check(existsSync(join(work, "IMG_7.jpg")), "an ending in capitals does not count as a taken name");
  await window.press(".under .clear");
  await window.until("document.querySelector('.start')", "the list, empty again");

  // Two hundred files at once.
  const many = join(base, "many");
  mkdirSync(many);
  const small200 = Array.from({ length: 200 }, (_, place) => join(many, `picture ${place}.png`));
  const tile = make("tile.png", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=1", "-frames:v", "1");
  small200.forEach((path) => copyFileSync(tile, path));
  await window.drop([many]);
  await window.until("document.querySelectorAll('.row').length >= 200", "two hundred files");
  console.log(`200 files shown; everything together holds ${memoryOf(window.child.pid).toFixed(0)} MB`);
  await window.picture("11-many");
  check(await window.ask("[...document.querySelectorAll('.stem')].slice(0, 12).map((one) => one.textContent).join() === Array.from({ length: 12 }, (_, place) => `picture ${place}`).join()"), "they stand in the order of Explorer");
  await window.ask("document.querySelector('button.ending').click()");
  await window.until("document.querySelector('.endings:popover-open label')", "the choice for all");
  await window.picture("11-for-all");
  await window.press(".endings:popover-open label input");
  await window.press(".endings:popover-open [data-ending=jpg]");
  check(await window.until("[...document.querySelectorAll('.ending:not(s)')].every((one) => one.textContent === 'jpg') && document.querySelector('.go').textContent.includes('200')", "one choice for all"), "one choice holds for all two hundred");
  await window.press(".kind .pick");
  await window.press(".endings:popover-open [data-ending=webp]");
  check(await window.until("[...document.querySelectorAll('.ending:not(s)')].every((one) => one.textContent === 'webp')", "the choice in the panel"), "and so does the one in the panel");
  const middle = (what) => `(({ top, bottom }) => (top + bottom) / 2)(document.querySelector("${what}").getBoundingClientRect())`;
  const right = (what) => `document.querySelector("${what}").getBoundingClientRect().right`;
  check(await window.ask(`Math.abs(${middle(".under .act")} - ${middle(".out .go")}) < 1 && Math.abs(${middle(".row .stem")} - ${middle(".side h1")}) < 1`), "the list and the panel keep to the same lines");
  check(await window.ask(`Math.abs(${right(".row .remove path")} - ${right(".under .clear")} + 10) < 1.5`), "and what stands at the right edge of the list ends in one place");
  const isSeen = "(() => { const { top, bottom } = document.querySelector('.under .act').getBoundingClientRect(); return top > 0 && bottom <= innerHeight; })()";
  const above = await window.ask(isSeen);
  await window.ask("document.querySelector('.rows').scrollTo(0, 1e6)");
  await sleep(200);
  check(above && (await window.ask(isSeen)) && (await window.ask("document.querySelector('.rows').scrollTop > 1000")), "files can be added from the first row to the last");
  await window.picture("11-last");
  const line = await window.ask("(({ left, width, top, height }) => [left + width / 2, top + height / 2])(document.querySelector('.slide i').getBoundingClientRect())");
  await window.pull(line, [line[0], 0]);
  await sleep(200);
  check(await window.ask("document.querySelector('.rows').scrollTop === 0"), "the line beside the list takes it back to the first row");

  // Closed while a folder is watched, the program goes on without its window and gives the memory back.
  const watch = (watches) => window.ask(`window.__TAURI_INTERNALS__.invoke("change_settings", { settings: { watches: ${watches}, folders: ${JSON.stringify([many])}, language: "tr", theme: null, saveIn: null } }).then(() => true)`);
  const shut = () => window.ask("[...document.querySelectorAll('.bar .buttons button')].at(-1).click()").catch(() => undefined);
  const isThere = () => fetch(`http://127.0.0.1:${window.port}/json/list`).then(() => true, () => false);
  await watch(true);
  await shut();
  for (let left = 1200; left > 0 && (await isThere()); left -= 1) await sleep(50);
  const alone = memoryOf(window.child.pid);
  check(window.child.exitCode === null && !(await isThere()) && alone < 50, `closed, the program goes on watching with ${alone.toFixed(0)} MB`);
  window = await open(window);
  check(await window.ask("Boolean(document.querySelector('.start'))"), `and its window comes back after ${window.seconds.toFixed(2)} s`);

  // A number becomes a bar code, and what the program knows of itself and of Windows is there.
  const number = join(work, "number.txt");
  writeFileSync(number, "4006381333931");
  await window.drop([number]);
  await window.until("document.querySelector('.endings button[data-ending=bars]')", "the codes of a number");
  await window.ask("document.querySelector('.endings button[data-ending=bars]').click()");
  await window.until("document.querySelector('img.code')?.complete", "the bar code");
  await window.picture("24-bars");
  await window.press(".go");
  await window.until("document.querySelector('.made b')?.textContent === 'number.svg'", "the bar code as a file");
  check(readFileSync(join(work, "number.svg"), "utf8").startsWith("<svg"), "a number becomes a bar code");
  const call = (name) => window.ask(`window.__TAURI_INTERNALS__.invoke("${name}")`);
  const [voices, about, now] = [await call("voices"), await call("about"), await call("settings")];
  check(voices.length > 0 && voices.every(({ name, language }) => name && language.includes("-")) && new Set(voices.map(({ name }) => name)).size === voices.length, `${voices.length} voices to choose from, each once`);
  check(about.version === "1.0.0" && now.startup === null && now.keptIn.startsWith(base), "without a package it does not start with Windows, and says where originals are");
  await window.ask("[...document.querySelectorAll('button')].find((button) => button.textContent.trim() === 'Kaldır').click()");
  await window.until("document.querySelector('.start')", "the empty window");

  // Closed in the middle of work without a watched folder: it ends, and nothing half made stays.
  await watch(false);
  await window.drop([film]);
  await window.until("document.querySelector('.line .limit')", "the video again");
  await window.ask("[...document.querySelectorAll('.line .limit')].at(-1).focus()");
  await window.type("5");
  await window.key("Enter", 13);
  const held = readdirSync(work).length;
  await window.press(".go");
  await window.until("document.querySelector('progress')?.value > 0.05", "the work");
  await shut();
  check((await over(window.child)) && readdirSync(work).length === held, "closed in the middle of work, it ends and leaves nothing behind");

  // Asked for without the window, as the menu of the file explorer does.
  const errand = join(base, "errand");
  mkdirSync(errand);
  const of = (name) => join(errand, name);
  ["one.heic", "two.heic"].forEach((name) => copyFileSync(photo, of(name)));
  const port = await freePort();
  const quiet = start(["--to", "jpg", of("one.heic"), of("two.heic")], port);
  let wasThere = false;
  for (let left = 1200; left > 0 && quiet.exitCode === null; left -= 1) {
    wasThere ||= await fetch(`http://127.0.0.1:${port}/json/list`).then(() => true, () => false);
    await sleep(50);
  }
  check(quiet.exitCode === 0 && !wasThere && ["one.jpg", "two.jpg"].every((name) => kindOf(of(name)).startsWith("mjpeg")), "two photos become JPG without a window, and the program ends");
  check(await over(start(["--quiet"], 0)), "started by Windows with nothing to watch, it ends");
  // The small window comes after a second. Work that ends in that moment must not leave it behind.
  const stayed = [];
  for (let many = 1; many <= 14; many += 1) {
    const place = join(base, `moment${many}`);
    mkdirSync(place);
    const files = Array.from({ length: many }, (_, at) => join(place, `${at}.heic`));
    files.forEach((path) => copyFileSync(photo, path));
    const brief = start(["--to", "jpg", ...files], 0);
    for (let left = 200; left > 0 && brief.exitCode === null; left -= 1) await sleep(50);
    if (brief.exitCode === null) {
      stayed.push(many);
      brief.kill();
    }
  }
  check(stayed.length === 0, `work that ends as its window comes ends the program too${stayed.length ? `, not with ${stayed} photos` : ""}`);
  // Started several times in the same moment, by a double click for instance: one of them does all the work.
  const crowd = join(base, "crowd");
  mkdirSync(crowd);
  const together = Array.from({ length: 6 }, (_, at) => join(crowd, `${at}.heic`));
  together.forEach((path) => copyFileSync(photo, path));
  const ended = await Promise.all(together.map((path) => start(["--to", "png", path], 0)).map(over));
  check(ended.every(Boolean) && together.every((path) => existsSync(path.replace("heic", "png"))), `six starts at once do the work of all six (${readdirSync(crowd).length - 6} done)`);
  // What fails is told by the small window. `one.jpg` is there already, so that the next one is `one (2).png`.
  window = await open(undefined, ["--to", "png", of("one.heic"), broken], ".card li");
  const told_ = await window.ask("document.body.innerText");
  check(existsSync(of("one (2).png")) && told_.includes("broken.jpg") && !told_.includes("one"), "the small window tells what could not be converted, and only that");
  check(await window.ask("Math.abs(innerHeight - document.querySelector('.card').getBoundingClientRect().height) < 1.5 && document.documentElement.scrollWidth <= innerWidth && !document.querySelector('.card .go')"), "it is as high as what it says, and offers no second try for a damaged file");
  await window.picture("14-card-failed");
  check(await over(start(["--to", "webp", of("two.heic")], 0)), "a second start hands its work over and ends");
  for (let left = 1200; left > 0 && !existsSync(of("two (2).webp")); left -= 1) await sleep(50);
  await window.until("document.querySelector('.card h1').textContent.startsWith('2 ')", "both results in the small window");
  check(existsSync(of("two (2).webp")), "the running program does it beside its small window");
  await window.press(".card .shut");
  check(await over(window.child), "with the small window closed, the program ends");

  // What is small enough already is left alone, and the small window says so.
  const length = readdirSync(work).length;
  window = await open(undefined, ["--under", "25MB", of("one.jpg")], ".card h1");
  check(await window.ask("document.querySelector('.card').innerText.includes('one.jpg') && document.querySelector('.card').innerText.includes('25 MB')"), "a file that is small enough already is named");
  await window.picture("18-card-light");
  await window.press(".card .shut");
  check((await over(window.child)) && readdirSync(work).length === length, "and no copy of it is made");

  // Long work is shown while it lasts, and a stop leaves nothing.
  window = await open(undefined, ["--under", "5MB", film], ".card progress");
  check(await window.ask("document.querySelector('.card h1').textContent === 'trip.mov'"), "long work shows its file in the small window");
  await window.until("document.querySelector('.card progress').value > 0.05", "the work in the small window");
  await window.picture("15-card-working");
  await window.press(".card .act");
  check((await over(window.child)) && readdirSync(work).length === length, "stopped there, it leaves nothing behind, and the program ends");

  // A changed layer is named, and the drawing opens in the large window.
  window = await open(undefined, ["--to", "cdr", drawing], ".card .changed");
  await window.picture("16-card-layers");
  await window.press(".card .changed .act");
  window.close();
  await sleep(1500);
  window = await open(window, [], ".look, .says");
  check(await window.ask("document.body.innerText.includes('badge')"), "a drawing with a changed layer opens from there in the large window");

  // A name with a slip, written while the large window is closed.
  await watch(true);
  await shut();
  for (let left = 1200; left > 0 && (await isThere()); left -= 1) await sleep(50);
  renameSync(small200[0], join(many, "picture 0.kpg"));
  window = await open(window, null, ".card .wrong");
  await window.picture("17-card-slip");
  check(await window.ask("document.querySelector('.card .wrong').textContent === 'kpg'"), "a wrong ending is told by the small window while the large one is closed");
  await window.press(".card .box");
  for (let left = 1200; left > 0 && (await isThere()); left -= 1) await sleep(50);
  check(kindOf(join(many, "picture 0.jpg")).startsWith("mjpeg") && !(await isThere()) && window.child.exitCode === null, "one click there makes it what was meant, and the small window goes");
  window = await open(window);
  await watch(false);
  const thousand = Array.from({ length: 1000 }, (_, place) => of(`ığüş 照片 ${place}, a & b.dat`));
  thousand.forEach((path) => writeFileSync(path, "x"));
  const list = join(tmpdir(), `converthing-${process.pid}.list`);
  writeFileSync(list, thousand.map((path) => path + EOL).join(""));
  await over(start(["--list", list], 0));
  await window.until("document.querySelectorAll('.row').length === 1000", "a thousand files from a list");
  check(!existsSync(list) && (await window.ask("document.querySelectorAll('.row')[999].textContent.includes('ığüş 照片 999, a & b')")), "a thousand files come whole, and the list is gone");
} catch (error) {
  check(false, error.stack);
  await window?.picture("failed").catch(() => undefined);
} finally {
  await window?.end();
  rmSync(base, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
}
console.log(isFine ? "WINDOW FINE" : "WINDOW FAILED");
process.exit(isFine ? 0 : 1);
