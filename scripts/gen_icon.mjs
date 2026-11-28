// Draws Orbit's icon from code: the suite's dark rounded tile with an amber ring and, in white,
// the moon that cuts into it. Writes platforms/windows/res/orbit.ico, assets/icon.png and
// assets/icon.svg. Run with: node scripts/gen_icon.mjs
import { writeFileSync } from "node:fs";
import { crc32, deflateSync } from "node:zlib";

const at = (p) => new URL(`../${p}`, import.meta.url);

// The design, in a 1024 × 1024 box. Each shape gives the distance from a point to its edge,
// negative inside, and writes itself as SVG.
const dot = (cx, cy, r) => ({
  sd: (x, y) => Math.hypot(x - cx, y - cy) - r,
  svg: (fill) => `<circle cx="${cx}" cy="${cy}" r="${r}" fill="${fill}"/>`,
});
// A ring with a round bite taken out of it.
const bittenRing = (cx, cy, r, w, bx, by, br) => ({
  sd: (x, y) => Math.max(Math.abs(Math.hypot(x - cx, y - cy) - r) - w / 2, br - Math.hypot(x - bx, y - by)),
  svg: (fill) => {
    const outer = r + w / 2;
    const inner = r - w / 2;
    const d = Math.hypot(bx - cx, by - cy);
    const ux = (bx - cx) / d;
    const uy = (by - cy) / d;
    // Where the bite's edge crosses a circle of the given radius, on one side or the other.
    const cross = (radius, side) => {
      const along = (d * d + radius * radius - br * br) / (2 * d);
      const off = Math.sqrt(radius * radius - along * along) * side;
      return `${(cx + along * ux - off * uy).toFixed(2)} ${(cy + along * uy + off * ux).toFixed(2)}`;
    };
    return `<path d="M${cross(outer, 1)}A${outer} ${outer} 0 1 1 ${cross(outer, -1)}A${br} ${br} 0 0 0 ${cross(inner, -1)}A${inner} ${inner} 0 1 0 ${cross(inner, 1)}A${br} ${br} 0 0 0 ${cross(outer, 1)}Z" fill="${fill}"/>`;
  },
});

// The tile is the same graphite in every app of the suite. The mark is this app's colour, light
// at the top and deep at the bottom, with one part in white.
const TILE = [[0x2f, 0x2f, 0x36], [0x19, 0x19, 0x1d]];
const WHITE = [0xf4, 0xf4, 0xf5];
const COLOUR = [[0xfc, 0xd3, 0x4d], [0xf5, 0x9e, 0x0b]];
// Each part of the mark, and whether it is the white one.
const MARK = [
  [bittenRing(512, 512, 190, 104, 664, 360, 116), false],
  [dot(664, 360, 80), true],
];

// How the tile sits in the square, and how big the mark is drawn.
const LAYOUTS = {
  normal: { inset: 72, scale: 1.1, hairlines: true, mark: MARK },
  // 24px and below: the tile fills more of the square and the mark is bolder, with no hairlines.
  small: { inset: 28, scale: 1.22, hairlines: false, mark: MARK },
};

const clamp = (v) => Math.max(0, Math.min(1, v));
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * clamp(t));
const hex = (c) => `#${c.map((v) => v.toString(16).padStart(2, "0")).join("")}`;

// The icon at `size` pixels, as RGBA with straight alpha.
function render(size, l = size <= 24 ? LAYOUTS.small : LAYOUTS.normal) {
  const unit = size / 1024;
  const side = 1024 - l.inset * 2;
  const radius = l.square ? 0 : Math.round(side * 0.25);
  const out = new Uint8Array(size * size * 4);
  for (let row = 0; row < size; row++) {
    for (let col = 0; col < size; col++) {
      const x = (col + 0.5) / unit;
      const y = (row + 0.5) / unit;
      // How far this point is from the tile's edge.
      const qx = Math.abs(x - 512) - (side / 2 - radius);
      const qy = Math.abs(y - 512) - (side / 2 - radius);
      const edge = Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - radius;
      const inside = clamp(0.5 - edge * unit);
      if (inside === 0) continue;
      let c = mix(TILE[0], TILE[1], (y - l.inset) / side);
      if (l.hairlines) {
        // A thin band just inside the edge: faint all round, brighter at the top, gone by half way down.
        const band = inside - clamp(0.5 - (edge + 4) * unit);
        const lit = 0.16 * (1 - clamp((y - l.inset - 2) / ((side - 4) / 2)));
        c = mix(mix(c, [255, 255, 255], band * 0.07), [255, 255, 255], band * lit);
      }
      // The mark is drawn larger than its numbers, about the middle of the square.
      const mx = (x - 512) / l.scale + 512;
      const my = (y - 512) / l.scale + 512;
      const colour = mix(COLOUR[0], COLOUR[1], (my - 230) / 570);
      for (const [shape, white] of l.mark) c = mix(c, white ? WHITE : colour, 0.5 - shape.sd(mx, my) * l.scale * unit);
      out.set([...c.map(Math.round), Math.round(inside * 255)], (row * size + col) * 4);
    }
  }
  return out;
}

function png(size) {
  const rgba = render(size);
  const n = 4; // bytes per pixel
  const stride = size * n + 1;
  const rows = Buffer.alloc(size * stride);
  for (let row = 0; row < size; row++) {
    for (let col = 0; col < size; col++) {
      for (let k = 0; k < n; k++) rows[row * stride + 1 + col * n + k] = rgba[(row * size + col) * 4 + k];
    }
  }
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const whole = Buffer.alloc(body.length + 8);
    whole.writeUInt32BE(data.length, 0);
    body.copy(whole, 4);
    whole.writeUInt32BE(crc32(body), body.length + 4);
    return whole;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(size, 0);
  head.writeUInt32BE(size, 4);
  head[8] = 8; // bits per channel
  head[9] = 6; // RGBA
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", head), chunk("IDAT", deflateSync(rows, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}

// One .ico image as a 32-bit bitmap: header, pixels bottom-up as BGRA, then a 1-bit transparency mask.
function bitmap(size) {
  const rgba = render(size);
  const maskRow = Math.ceil(size / 32) * 4;
  const head = Buffer.alloc(40);
  head.writeUInt32LE(40, 0);
  head.writeInt32LE(size, 4);
  head.writeInt32LE(size * 2, 8);
  head.writeUInt16LE(1, 12);
  head.writeUInt16LE(32, 14);
  head.writeUInt32LE(size * size * 4 + maskRow * size, 20);
  const colour = Buffer.alloc(size * size * 4);
  const mask = Buffer.alloc(maskRow * size);
  for (let y = 0; y < size; y++) {
    const row = size - 1 - y;
    for (let x = 0; x < size; x++) {
      const s = (y * size + x) * 4;
      const d = (row * size + x) * 4;
      colour[d] = rgba[s + 2];
      colour[d + 1] = rgba[s + 1];
      colour[d + 2] = rgba[s];
      colour[d + 3] = rgba[s + 3];
      if (rgba[s + 3] === 0) mask[row * maskRow + (x >> 3)] |= 0x80 >> (x & 7);
    }
  }
  return Buffer.concat([head, colour, mask]);
}

// 256px is stored as PNG and the rest as bitmaps, which is what Windows tools expect.
function ico(sizes) {
  const images = sizes.map((size) => (size >= 256 ? png(size) : bitmap(size)));
  const head = Buffer.alloc(6 + 16 * sizes.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let offset = head.length;
  sizes.forEach((size, i) => {
    const e = 6 + 16 * i;
    head[e] = size >= 256 ? 0 : size;
    head[e + 1] = size >= 256 ? 0 : size;
    head.writeUInt16LE(1, e + 4);
    head.writeUInt16LE(32, e + 6);
    head.writeUInt32LE(images[i].length, e + 8);
    head.writeUInt32LE(offset, e + 12);
    offset += images[i].length;
  });
  return Buffer.concat([head, ...images]);
}

// The same drawing as an SVG, for the README and anywhere else that wants a vector.
function svg() {
  const l = LAYOUTS.normal;
  const side = 1024 - l.inset * 2;
  const radius = Math.round(side * 0.25);
  const hairline = `x="${l.inset + 2}" y="${l.inset + 2}" width="${side - 4}" height="${side - 4}" rx="${radius - 2}"`;
  return `<svg width="1024" height="1024" viewBox="0 0 1024 1024" fill="none" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <linearGradient id="orbit-bg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="${hex(TILE[0])}"/><stop offset="1" stop-color="${hex(TILE[1])}"/></linearGradient>
    <linearGradient id="orbit-hi" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".16"/><stop offset=".5" stop-color="#fff" stop-opacity="0"/></linearGradient>
    <linearGradient id="orbit-mk" gradientUnits="userSpaceOnUse" x1="0" y1="230" x2="0" y2="800"><stop offset="0" stop-color="${hex(COLOUR[0])}"/><stop offset="1" stop-color="${hex(COLOUR[1])}"/></linearGradient>
  </defs>
  <rect x="${l.inset}" y="${l.inset}" width="${side}" height="${side}" rx="${radius}" fill="url(#orbit-bg)"/>
  <rect ${hairline} stroke="#fff" stroke-opacity=".07" stroke-width="4"/>
  <rect ${hairline} stroke="url(#orbit-hi)" stroke-width="4"/>
  <g transform="translate(512 512) scale(${l.scale}) translate(-512 -512)">
    ${l.mark.map(([shape, white]) => shape.svg(white ? hex(WHITE) : "url(#orbit-mk)")).join("\n    ")}
  </g>
</svg>
`;
}

writeFileSync(at("platforms/windows/res/orbit.ico"), ico([16, 20, 24, 32, 40, 48, 64, 256]));
writeFileSync(at("assets/icon.png"), png(256));
writeFileSync(at("assets/icon.svg"), svg());
console.log("wrote platforms/windows/res/orbit.ico, assets/icon.png, assets/icon.svg");
