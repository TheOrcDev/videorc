// Shared by Pixel Valley and Rainy Window: dice for whole numbers. The same
// cell always throws the same number, so both pictures are the same everywhere.

/** Mixes 32 bits (lowbias32 by Chris Wellons, public domain). */
uint mixBits(uint h) {
  h = (h ^ (h >> 16)) * 0x7feb352du;
  h = (h ^ (h >> 15)) * 0x846ca68bu;
  return h ^ (h >> 16);
}

/** 32 random bits for a cell; `throwing` tells its throws apart. */
uint diceBits(ivec2 cell, int throwing) {
  uint row = mixBits(uint(cell.y) * 0x85ebca77u + uint(throwing) * 0xc2b2ae3du);
  return mixBits((uint(cell.x) * 0x9e3779b1u) ^ row);
}

/** 0 to 1 for a cell. */
float dice(ivec2 cell, int throwing) { return random1(diceBits(cell, throwing)); }

/** 0 to 1 for one whole number. */
float dice(int cell, int throwing) { return dice(ivec2(cell, 17), throwing); }
