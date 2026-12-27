// Shared by Smoke and Veils, behind `field_kit.glsl`.

/**
 * A thin sheet folded in depth and seen on edge: in x how much of it falls on
 * the pixel, in y from which part of it, -1 to 1. The sheet is a chain of
 * parabolas, and each one gives exactly where it crosses the pixel, so a fold
 * is sharp at any size and has no noise. `fibers` holds where its three sizes
 * of threads start and how strong they are, `nodes` the points of the chain.
 */
vec2 foldedSheet(vec2 at, vec2 scale, vec4 tall, vec4 along, vec4 across, vec4 phase, float blur, float pixel, vec4 fibers, int nodes) {
  float ds = 2.0 / float(nodes - 1);
  phase += along * at.x - across;
  vec4 rise = sin(phase);
  vec4 run = cos(phase);
  vec4 stepRise = sin(across * ds);
  vec4 stepRun = cos(across * ds);
  float soft = max(1.2 * pixel, blur / scale.y);
  // The widest a pixel can be on this sheet.
  float widest = length(vec2(scale.y, dot(tall, abs(along)) * scale.x)) * soft;
  float s = -1.0;
  float q0 = 0.0;
  float q1 = 0.0;
  float sum = 0.0;
  float from = 0.0;
  for (int j = 0; j < nodes; j++) {
    float q2 = s + dot(tall, rise) - at.y;
    if (j > 1) {
      // From one middle to the next, with the node as handle: lo + 2 B t + A t^2.
      float lo = 0.5 * (q0 + q1);
      float hi = 0.5 * (q1 + q2);
      // The piece stays between its two ends and its handle: most don't touch the pixel.
      bool touches = min(min(lo, hi), q1) < widest && max(max(lo, hi), q1) > -widest;
      if (touches) {
        float A = lo - 2.0 * q1 + hi;
        float B = q1 - lo;
        if (abs(A) < 1e-4) {
          B -= 0.5 * (1e-4 - A);
          A = 1e-4;
        }
        float lean = dot(tall * along, run) * scale.x;
        float w = length(vec2(scale.y, lean)) * soft;
        // Where both ways of the parabola enter the pixel and leave it; four
        // widths make a soft pixel.
        vec4 reach = w * vec4(0.25, 0.5, 0.75, 1.0);
        vec4 above = B * B - A * (lo + reach);
        vec4 under = sqrt(max(above + 2.0 * A * reach, 0.0));
        above = sqrt(max(above, 0.0));
        vec4 t0 = clamp((above - B) / A, 0.0, 1.0);
        vec4 t1 = clamp((under - B) / A, 0.0, 1.0);
        vec4 t2 = clamp((-above - B) / A, 0.0, 1.0);
        vec4 t3 = clamp((-under - B) / A, 0.0, 1.0);
        vec2 part = vec2(dot(abs(t0 - t1), vec4(1.0)), dot(abs(t2 - t3), vec4(1.0))) * 0.2 * ds / w;
        if (part.x + part.y > 0.0) {
          vec2 much = abs(vec2(t0.w - t1.w, t2.w - t3.w)) * ds;
          vec2 where = s + (0.5 * vec2(t0.w + t1.w, t2.w + t3.w) - 1.5) * ds;
          vec2 inside = 1.0 - where * where;
          part *= inside * inside;
          // Threads that fold with it. They fade when the pixel holds more than one.
          float fine = 19.0;
          for (int k = 0; k < 3; k++) {
            part *= 1.0 + fibers.w * cos(where * fine + fibers[k]) * exp(-0.02 * much * much * fine * fine);
            fine *= 2.4622888;
          }
          sum += part.x + part.y;
          from += dot(part, where);
        }
      }
    }
    q0 = q1;
    q1 = q2;
    s += ds;
    vec4 last = rise;
    rise = rise * stepRun + run * stepRise;
    run = run * stepRun - last * stepRise;
  }
  return vec2(sum, from / max(sum, 1e-4));
}

