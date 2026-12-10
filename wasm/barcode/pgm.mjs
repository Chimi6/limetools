// Reads a binary PGM (P5, 8-bit): { width, height, gray }. For the tests.
export function readPgm(bytes) {
  let i = 0;
  const fields = [];
  while (fields.length < 4) {
    while (i < bytes.length && /\s/.test(String.fromCharCode(bytes[i]))) i++;
    if (bytes[i] === 0x23) {
      while (i < bytes.length && bytes[i] !== 0x0a) i++;
      continue;
    }
    const start = i;
    while (i < bytes.length && !/\s/.test(String.fromCharCode(bytes[i]))) i++;
    fields.push(new TextDecoder().decode(bytes.subarray(start, i)));
  }
  if (fields[0] !== "P5" || fields[3] !== "255") throw new Error("not an 8-bit binary PGM");
  const width = Number(fields[1]);
  const height = Number(fields[2]);
  return { width, height, gray: bytes.subarray(i + 1, i + 1 + width * height) };
}

/** Gray to RGBA, as a canvas would hand it over. */
export function toRgba(gray) {
  const rgba = new Uint8ClampedArray(gray.length * 4);
  for (let k = 0; k < gray.length; k++) {
    rgba[4 * k] = rgba[4 * k + 1] = rgba[4 * k + 2] = gray[k];
    rgba[4 * k + 3] = 255;
  }
  return rgba;
}
