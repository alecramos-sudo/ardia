import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

export const SITES = {
  docpad: { title: "Trip plan — Docpad", tint: "#4f7cff", glyph: "D" },
  lexicon: { title: "meadow | Lexicon dictionary", tint: "#2f9e6b", glyph: "L" },
  crumbs: { title: "Crumbs — Brown butter oat cookies", tint: "#d9822b", glyph: "C" },
  dailyledger: { title: "The Daily Ledger", tint: "#2b2b2b", glyph: "L" },
  ferry: { title: "Ferry times — Harbor Line", tint: "#1f8fbf", glyph: "F" },
  hostel: { title: "Hostel by the pier", tint: "#c2547a", glyph: "H" },
  eats: { title: "Eats — Dinner near you", tint: "#e0533d", glyph: "E" },
  trails: { title: "Ridge Trail Map", tint: "#5d8c3a", glyph: "T" },
  library: { title: "City Library — Holds", tint: "#7a5cc7", glyph: "B" },
  roadmap: { title: "Roadmap — Q1", tint: "#3a6fd8", glyph: "R" },
  changelog: { title: "Changelog", tint: "#6b6b6b", glyph: "C" },
  chat: { title: "Chat — Team", tint: "#7c4dff", glyph: "C" },
  mail: { title: "Inbox — Mail", tint: "#2f7de1", glyph: "M" },
  calendar: { title: "Calendar — This week", tint: "#e5484d", glyph: "31" },
  notes: { title: "Notes — Ideas", tint: "#f2b200", glyph: "N" },
  forum: { title: "Threadly · The best sourdough starter?", tint: "#ff6a3d", glyph: "T" },
  groceries: { title: "Groceries — This week", tint: "#3fa34d", glyph: "G" },
  weather: { title: "Weather — Harbor City", tint: "#3aa0e8", glyph: "W" },
  coastline: { title: "Night Drive — Coastline FM", tint: "#ff7a59", glyph: "C", media: { title: "Night Drive", artist: "Coastline FM", art: ["0xff7a59", "0x6a2cff"], tone: 220 } },
  deskradio: { title: "Morning Pages — Desk Radio", tint: "#2fbf9f", glyph: "D", media: { title: "Morning Pages", artist: "Desk Radio", art: ["0x2fbf9f", "0xf2e85c"], tone: 262 } },
  fieldnotes: { title: "Rain on Tin — Field Notes", tint: "#4a7bd0", glyph: "F", media: { title: "Rain on Tin", artist: "Field Notes", art: ["0x4a7bd0", "0x1b1f3a"], tone: 196 } },
};

export const urlOf = (name, path = "/") => `http://${name}.example${path}`;
export const titleOf = (name) => SITES[name].title;

function page(name, site) {
  const media = site.media
    ? `<audio id="m" src="/tone-${name}.m4a" loop autoplay></audio>
<script>
const m = document.getElementById("m");
m.volume = 0.6;
navigator.mediaSession.metadata = new MediaMetadata({ title: ${JSON.stringify(site.media.title)}, artist: ${JSON.stringify(site.media.artist)}, artwork: [{ src: "/art-${name}.png", sizes: "512x512", type: "image/png" }] });
m.play().catch(() => {});
</script>`
    : "";
  return `<!doctype html><html><head><meta charset="utf-8"><title>${site.title}</title><link rel="icon" type="image/png" href="/favicon-${name}.png"></head>
<body style="margin:0;min-height:100vh;background:linear-gradient(160deg,${site.tint}22,#f6f1e8 60%);font:600 34px/1.2 -apple-system,Helvetica,sans-serif;color:#222;display:flex;align-items:center;justify-content:center">${site.title}${media}</body></html>`;
}

const hex = (tint) => `0x${tint.slice(1)}`;
const shade = (tint) => `0x${[1, 3, 5].map((i) => Math.round(parseInt(tint.slice(i, i + 2), 16) * 0.55).toString(16).padStart(2, "0")).join("")}`;

function iconFile(cache, name, tint) {
  mkdirSync(cache, { recursive: true });
  const icon = join(cache, `favicon-${name}.png`);
  if (!existsSync(icon)) execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", `gradients=s=64x64:c0=${hex(tint)}:c1=${shade(tint)}:x0=0:y0=0:x1=64:y1=64:d=1`, "-frames:v", "1", icon]);
}

function mediaFiles(cache, name, media) {
  const art = join(cache, `art-${name}.png`);
  if (!existsSync(art)) execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", `gradients=s=512x512:c0=${media.art[0]}:c1=${media.art[1]}:x0=0:y0=0:x1=512:y1=512:d=1`, "-frames:v", "1", art]);
  const tone = join(cache, `tone-${name}.m4a`);
  if (!existsSync(tone)) execFileSync("ffmpeg", ["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", `sine=frequency=${media.tone}:duration=240`, "-af", "volume=-38dB", "-c:a", "aac", "-b:a", "48k", tone]);
}

export function rangeOf(header, length) {
  const asked = /^bytes=(\d+)-(\d*)$/.exec(header ?? "");
  if (!asked) return null;
  const start = Number(asked[1]);
  const end = Math.min(asked[2] ? Number(asked[2]) : length - 1, length - 1);
  if (start >= length || start > end) return "unsatisfiable";
  return { start, end };
}

export function serveStandIns(port, cache) {
  for (const [name, site] of Object.entries(SITES)) {
    iconFile(cache, name, site.tint);
    if (site.media) mediaFiles(cache, name, site.media);
  }
  const server = createServer((req, res) => {
    if (req.url === "/favicon.ico") return res.writeHead(404).end();
    const name = String(req.headers.host ?? "").split(":")[0].replace(/\.example$/, "");
    const site = SITES[name];
    const path = new URL(req.url ?? "/", "http://x").pathname;
    if (!site) return res.writeHead(404).end();
    const file = /^\/((art|tone|favicon)-[a-z]+\.(png|m4a))$/.exec(path);
    if (file && existsSync(join(cache, file[1]))) {
      const bytes = readFileSync(join(cache, file[1]));
      const type = file[3] === "png" ? "image/png" : "audio/mp4";
      const range = rangeOf(req.headers.range, bytes.length);
      if (range === "unsatisfiable") return res.writeHead(416, { "content-range": `bytes */${bytes.length}` }).end();
      if (range) {
        const { start, end } = range;
        return res.writeHead(206, { "content-type": type, "accept-ranges": "bytes", "content-range": `bytes ${start}-${end}/${bytes.length}`, "content-length": end - start + 1 }).end(bytes.subarray(start, end + 1));
      }
      return res.writeHead(200, { "content-type": type, "accept-ranges": "bytes", "content-length": bytes.length }).end(bytes);
    }
    return res.writeHead(200, { "content-type": "text/html; charset=utf-8" }).end(page(name, site));
  });
  return new Promise((resolve) => server.listen(port, "127.0.0.1", () => resolve(server)));
}
