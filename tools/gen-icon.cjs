// Generates icons/icon.png (32x32) and icons/icon.ico (PNG-in-ICO) without deps.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const SIZE = 32;
const BLUE = [47, 127, 224, 255];
const WHITE = [255, 255, 255, 255];

// 5x7 bitmap glyphs
const GLYPHS = {
  A: ["01110","10001","10001","11111","10001","10001","10001"],
  I: ["01110","00100","00100","00100","00100","00100","01110"],
};

function drawText(pixels, text, offsetX, offsetY, color) {
  let x = offsetX;
  for (const ch of text) {
    const rows = GLYPHS[ch];
    if (!rows) { x += 6; continue; }
    rows.forEach((row, ry) => {
      for (let rx = 0; rx < 5; rx++) {
        if (row[rx] === "1") {
          for (let sy = 0; sy < 2; sy++) {
            for (let sx = 0; sx < 2; sx++) {
              const px = x + rx * 2 + sx;
              const py = offsetY + ry * 2 + sy;
              const off = (py * SIZE + px) * 4;
              pixels[off] = color[0];
              pixels[off + 1] = color[1];
              pixels[off + 2] = color[2];
              pixels[off + 3] = color[3];
            }
          }
        }
      }
    });
    x += 12; // 5px*2 + 2px spacing
  }
}

function roundRect(pixels, r) {
  for (let y = 0; y < SIZE; y++) {
    for (let x = 0; x < SIZE; x++) {
      const dx = Math.min(x, SIZE - 1 - x);
      const dy = Math.min(y, SIZE - 1 - y);
      const inside =
        dx >= r || dy >= r
          ? true
          : (r - dx) * (r - dx) + (r - dy) * (r - dy) <= r * r;
      if (!inside) continue;
      const off = (y * SIZE + x) * 4;
      pixels[off] = BLUE[0];
      pixels[off + 1] = BLUE[1];
      pixels[off + 2] = BLUE[2];
      pixels[off + 3] = BLUE[3];
    }
  }
}

// build pixel buffer
const pixels = new Uint8Array(SIZE * SIZE * 4); // transparent
roundRect(pixels, 7);
// center "AI": 2 chars * 10px wide + 2px spacing = 22px => x offset 5; text height 14 => y offset 9
drawText(pixels, "AI", 5, 9, WHITE);

// ---- PNG encode ----
const crcTable = [];
for (let n = 0; n < 256; n++) {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  crcTable[n] = c >>> 0;
}
function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const typeB = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeB, data])));
  return Buffer.concat([len, typeB, data, crc]);
}

// scanlines with filter byte 0
const raw = Buffer.alloc(SIZE * (SIZE * 4 + 1));
for (let y = 0; y < SIZE; y++) {
  raw[y * (SIZE * 4 + 1)] = 0;
  pixels.copy
    ? null
    : null;
  Buffer.from(pixels.buffer, y * SIZE * 4, SIZE * 4).copy(raw, y * (SIZE * 4 + 1) + 1);
}
const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(SIZE, 0);
ihdr.writeUInt32BE(SIZE, 4);
ihdr[8] = 8; // bit depth
ihdr[9] = 6; // color type RGBA
const idat = zlib.deflateSync(raw);
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", ihdr),
  chunk("IDAT", idat),
  chunk("IEND", Buffer.alloc(0)),
]);

// ---- ICO (PNG-compressed, single image) ----
const icoHeader = Buffer.alloc(6);
icoHeader.writeUInt16LE(0, 0); // reserved
icoHeader.writeUInt16LE(1, 2); // type: icon
icoHeader.writeUInt16LE(1, 4); // count
const entry = Buffer.alloc(16);
entry[0] = SIZE; // width
entry[1] = SIZE; // height
entry[2] = 0; // colors
entry[3] = 0;
entry.writeUInt16LE(1, 4); // planes
entry.writeUInt16LE(32, 6); // bpp
entry.writeUInt32LE(png.length, 8);
entry.writeUInt32LE(6 + 16, 12); // offset
const ico = Buffer.concat([icoHeader, entry, png]);

const outDir = path.join(__dirname, "..", "src-tauri", "icons");
fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(path.join(outDir, "icon.png"), png);
fs.writeFileSync(path.join(outDir, "icon.ico"), ico);
console.log(`icon.png (${png.length} bytes), icon.ico (${ico.length} bytes) written to ${outDir}`);
