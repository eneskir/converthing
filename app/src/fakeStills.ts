/** Pictures of a boat trip that was never filmed, to look at the screens in a browser. Never part of the program. */
import { clock } from "./stills.ts";
import type { StillsBridge } from "./stillsBridge.ts";

const SECONDS = 108;
const wait = (time: number) => new Promise((done) => setTimeout(done, time));
const mix = (one: number[], other: number[], share: number) => `rgb(${one.map((part, place) => Math.round(part + (other[place]! - part) * share)).join(" ")})`;

function lake(context: OffscreenCanvasRenderingContext2D, second: number, [left, top, width, height]: [number, number, number, number]) {
  const at = second / SECONDS;
  const warm = 0.5 - 0.5 * Math.cos(at * Math.PI * 1.6);
  const shore = height * 0.56;
  context.save();
  context.beginPath();
  context.rect(left, top, width, height);
  context.clip();
  context.translate(left, top);
  const fade = (from: number, to: number, above: string, below: string) => {
    const shade = context.createLinearGradient(0, from, 0, to);
    shade.addColorStop(0, above);
    shade.addColorStop(1, below);
    context.fillStyle = shade;
    context.fillRect(0, from, width, to - from);
  };
  const low = mix([222, 226, 214], [244, 186, 138], warm);
  fade(0, shore, mix([104, 150, 190], [92, 104, 150], warm), low);
  context.fillStyle = "rgb(255 240 206)";
  context.beginPath();
  context.arc(width * (0.72 - at * 0.35), shore * (0.35 + at * 0.45), width * 0.027, 0, 7);
  context.fill();
  for (const [rise, speed, shade] of [[0.3, 0.4, "rgb(108 128 138)"], [0.2, 1, "rgb(72 98 98)"], [0.1, 2.2, "rgb(40 68 60)"]] as const) {
    context.fillStyle = shade;
    context.beginPath();
    context.moveTo(0, shore);
    for (let x = 0; x <= width; x += 4) {
      const far = (x / width + at * speed) * 3;
      context.lineTo(x, shore - height * rise * (0.62 + 0.2 * Math.sin(far * 1.7 + rise * 9) + 0.12 * Math.sin(far * 2.9)));
    }
    context.lineTo(width, shore);
    context.fill();
  }
  fade(shore, height, low, "rgb(36 62 78)");
  const tilt = Math.sin(at * 30) * height * 0.018;
  for (const [half, peak, shade] of [[0.14, 0.765, "rgb(126 74 44)"], [0.1, 0.8, "rgb(84 48 30)"]] as const) {
    context.fillStyle = shade;
    context.beginPath();
    context.moveTo(width * (0.5 - half), height);
    context.lineTo(width / 2, height * peak + tilt);
    context.lineTo(width * (0.5 + half), height);
    context.fill();
  }
  context.restore();
}

async function drawn(width: number, height: number, draw: (context: OffscreenCanvasRenderingContext2D) => void) {
  const canvas = new OffscreenCanvas(width, height);
  draw(canvas.getContext("2d")!);
  return URL.createObjectURL(await canvas.convertToBlob());
}

const still = (second: number, longest: number) => {
  const [width, height] = [longest, Math.round((longest * 9) / 16)];
  return drawn(width, height, (context) => lake(context, second, [0, 0, width, height]));
};

export const stills: StillsBridge = {
  async at(_, second, longest) {
    await wait(60);
    return still(second, longest);
  },
  async best(_, longest) {
    await wait(700);
    return { second: 42.3, picture: await still(42.3, longest) };
  },
  count: async (_, every, part) => Math.floor(((part?.[1] ?? SECONDS) - (part?.[0] ?? 0) - 0.0005) / every) + 1,
  async sheet(_, wanted, tell) {
    for (let done = 0; done < 1; done += 0.1) {
      tell(done);
      await wait(70);
    }
    // As the converter lays them.
    const count = wanted ?? 20;
    const columns = Math.ceil(Math.sqrt(count));
    const rows = Math.ceil(count / columns);
    const [wide, high, gap, words] = [600, 338, 19, 25];
    const line = Math.round(words * 1.75);
    const picture = await drawn(columns * (wide + gap) + 3 * gap, rows * (high + gap + line) + 3 * gap, (context) => {
      context.fillStyle = "#fff";
      context.fillRect(0, 0, 1e4, 1e4);
      context.font = `${words}px "Segoe UI"`;
      for (let place = 0; place < count; place += 1) {
        const second = ((place + 0.5) / count) * SECONDS;
        const [left, top] = [2 * gap + (place % columns) * (wide + gap), 2 * gap + Math.floor(place / columns) * (high + gap + line)];
        lake(context, second, [left, top, wide, high]);
        context.fillStyle = "#555";
        context.fillText(clock(Math.floor(second), "en"), left, top + high + words * 1.4);
      }
    });
    return { picture, count: new URLSearchParams(location.search).has("plain") ? null : count };
  },
};
