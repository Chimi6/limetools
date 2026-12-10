// A small GIF decoder for the tests (smoke.mjs, bench): composites frames
// the way browsers do (disposal 1 keep, 2 restore to transparent, 3 restore
// to previous) and returns every frame as the viewer sees it. Not shipped.

export function decodeGif(bytes) {
  const d = bytes;
  const u16 = (i) => d[i] | (d[i + 1] << 8);
  const sig = String.fromCharCode(...d.subarray(0, 6));
  if (sig !== "GIF89a" && sig !== "GIF87a") throw new Error("not a GIF");
  const width = u16(6);
  const height = u16(8);
  let pos = 13;
  const table = (bits) => {
    const n = 1 << (bits + 1);
    const t = d.subarray(pos, pos + 3 * n);
    pos += 3 * n;
    return t;
  };
  const global = d[10] & 0x80 ? table(d[10] & 7) : null;
  let canvas = new Uint8Array(width * height * 4);
  const frames = [];
  let repeat = null;
  let delay = 0, disposal = 0, transparent = -1;
  const blocks = () => {
    const parts = [];
    for (;;) {
      const len = d[pos++];
      if (len === 0) break;
      parts.push(d.subarray(pos, pos + len));
      pos += len;
    }
    return parts;
  };
  for (;;) {
    const b = d[pos++];
    if (b === 0x3b || b === undefined) break;
    if (b === 0x21) {
      const label = d[pos++];
      const parts = blocks();
      if (label === 0xf9) {
        const p = parts[0];
        disposal = (p[0] >> 2) & 7;
        delay = p[1] | (p[2] << 8);
        transparent = p[0] & 1 ? p[3] : -1;
      } else if (label === 0xff && String.fromCharCode(...parts[0]) === "NETSCAPE2.0") {
        repeat = parts[1][1] | (parts[1][2] << 8);
      }
      continue;
    }
    if (b !== 0x2c) throw new Error(`bad block 0x${b.toString(16)} at ${pos - 1}`);
    const left = u16(pos), top = u16(pos + 2), fw = u16(pos + 4), fh = u16(pos + 6), f = d[pos + 8];
    pos += 9;
    const pal = f & 0x80 ? table(f & 7) : global;
    const interlaced = (f & 0x40) !== 0;
    const mcs = d[pos++];
    const data = blocks();
    const values = lzw(data, mcs, fw * fh);
    const before = canvas.slice();
    const rows = [];
    if (interlaced) for (const [s, st] of [[0, 8], [4, 8], [2, 4], [1, 2]]) for (let y = s; y < fh; y += st) rows.push(y);
    else for (let y = 0; y < fh; y++) rows.push(y);
    rows.forEach((y, k) => {
      for (let x = 0; x < fw; x++) {
        const v = values[k * fw + x];
        if (v === transparent) continue;
        const cx = left + x, cy = top + y;
        if (cx >= width || cy >= height) continue;
        const i = (cy * width + cx) * 4;
        canvas[i] = pal[v * 3];
        canvas[i + 1] = pal[v * 3 + 1];
        canvas[i + 2] = pal[v * 3 + 2];
        canvas[i + 3] = 255;
      }
    });
    frames.push({ rgba: canvas.slice(), delay, disposal, rect: [left, top, fw, fh], localPalette: (f & 0x80) !== 0, transparent });
    if (disposal === 2) {
      for (let y = top; y < Math.min(height, top + fh); y++) canvas.fill(0, (y * width + left) * 4, (y * width + Math.min(width, left + fw)) * 4);
    } else if (disposal === 3) {
      canvas = before;
    }
    delay = 0; disposal = 0; transparent = -1;
  }
  return { width, height, repeat, frames };
}

function lzw(parts, mcs, limit) {
  let total = 0;
  for (const p of parts) total += p.length;
  const s = new Uint8Array(total);
  let o = 0;
  for (const p of parts) { s.set(p, o); o += p.length; }
  const clear = 1 << mcs, eoi = clear + 1;
  const prefix = new Uint16Array(4096), suffix = new Uint8Array(4096), length = new Uint16Array(4096);
  for (let i = 0; i < clear; i++) { suffix[i] = i; length[i] = 1; }
  const out = new Uint8Array(limit);
  let n = 0, size = mcs + 1, next = clear + 2, old = -1, acc = 0, bits = 0, i = 0;
  // Writes the string for code `c` at `n`, returns its first value.
  const emit = (c) => {
    const len = length[c];
    let x = c;
    for (let p = n + len - 1; p >= n; p--) {
      if (p < limit) out[p] = suffix[x];
      x = prefix[x];
    }
    const first = n < limit ? out[n] : 0;
    n += len;
    return first;
  };
  for (;;) {
    while (bits < size) {
      if (i >= s.length) return out;
      acc |= s[i++] << bits;
      bits += 8;
    }
    const code = acc & ((1 << size) - 1);
    acc >>>= size;
    bits -= size;
    if (code === clear) { size = mcs + 1; next = clear + 2; old = -1; continue; }
    if (code === eoi) return out;
    if (old < 0) {
      emit(code);
    } else if (code < next) {
      const first = emit(code);
      if (next < 4096) { prefix[next] = old; suffix[next] = first; length[next] = length[old] + 1; next++; }
    } else {
      // KwKwK: the old string plus its own first value.
      const first = emit(old);
      if (n < limit) out[n] = first;
      n++;
      if (next < 4096) { prefix[next] = old; suffix[next] = first; length[next] = length[old] + 1; next++; }
    }
    if (next === 1 << size && size < 12) size++;
    old = code;
    if (n >= limit) return out;
  }
}
