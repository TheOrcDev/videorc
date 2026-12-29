# Third-party notices

Videorc is licensed under the GNU Affero General Public License v3.0 (see
`LICENSE`). This file lists third-party work included in Videorc under other
terms.

## React Bits

The ten live backgrounds (Silk, Side Rays, Plasma Wave, Liquid Chrome, Line
Waves, Beams, Color Bends, Dither, Ferrofluid and Ghost Fibers) are ported
from React Bits by David Haz, https://reactbits.dev and
https://github.com/DavidHDev/react-bits.

- Files:
  - `crates/videorc-backend/src/live_background/glsl/` and its Metal and
    D3D11 ports;
  - `apps/desktop/src/shared/live-background-webgl.js`;
  - the posters and thumbnails named `live-*.webp`.
- Licence: MIT + Commons Clause License Condition v1.0, copyright (c) 2026
  David Haz.
- Permission: the author gave Videorc permission to include the ported
  shaders, 2026-10-24.
- Videorc ships them as part of the application only. It does not sell,
  sublicense or redistribute them on their own, as a pack, or as a port of
  React Bits' Background Studio.

```
MIT + Commons Clause License Condition v1.0

Copyright (c) 2026 David Haz

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, and distribute the Software as part of
an application, website, or product, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

Commons Clause Restriction: You may use this Software, including for any
commercial purpose, so long as you do not sell, sublicense, or redistribute
the components themselves - whether alone, in a bundle, or as a ported
version.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Shader helpers

Some background shaders in `crates/videorc-backend/src/live_background/` (GLSL,
Metal and D3D11) and `apps/desktop/src/shared/` contain small helper functions
by these authors, under the MIT License below.

- **The slope of the gradient noise** in some background shaders, by Inigo
  Quilez, https://iquilezles.org/articles/gradientnoise/ and
  https://www.shadertoy.com/view/XdXBRH. Versions up to 0.40.3 contain it (it
  came with 0.40.3); the lines have since been rewritten.
  Copyright © 2017 Inigo Quilez
- **Classic Perlin noise** in Beams and Dither, by Stefan Gustavson with Ian
  McEwan of Ashima Arts, https://github.com/ashima/webgl-noise.
  Copyright (C) 2011 by Ashima Arts (Simplex noise),
  Copyright (C) 2011-2016 by Stefan Gustavson (Classic noise and others)
- **The hash without sine** in Ferrofluid, Ghost Fibers and the rooms (Sea
  Villa, Robot Room), by David Hoskins,
  https://www.shadertoy.com/view/4djSRW.
  Copyright (c)2014 David Hoskins.
- **The ACES tone curve** in Beams, by Stephen Hill, from Baking Lab,
  https://github.com/TheRealMJP/BakingLab, in the form three.js uses,
  https://github.com/mrdoob/three.js.
  Copyright (c) 2016 MJP, Copyright © 2010-2023 three.js authors
- **The PCG hash** in Beams, Color Bends, Ghost Fibers, Side Rays and Line
  Waves, by Melissa O'Neill, https://www.pcg-random.org, offered under the
  Apache License 2.0 or the MIT License; Videorc uses it under the MIT License.
  Copyright (c) 2014-2017 Melissa O'Neill and PCG Project contributors

```
The MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## libsrt

The SRT Camera (plan 255) receives SRT with libsrt, the Secure Reliable
Transport library by Haivision, https://github.com/Haivision/srt.

- Files: the macOS app's `Contents/Resources/libsrt/`, built from the
  unmodified v1.5.7 source archive by `scripts/build-libsrt-macos.sh`.
- Licence: Mozilla Public License 2.0, in `licenses/libsrt/LICENSE.txt`;
  the source archive and its SHA-256 are in `licenses/libsrt/SOURCE.txt`.
  MPL-2.0 lets a larger work be licensed under the AGPL-3.0 (its Secondary
  License clause); libsrt's files carry no "Incompatible With Secondary
  Licenses" notice.
- libsrt includes code from UDT (Copyright (c) 2001 - 2011, The Board of
  Trustees of the University of Illinois) under a BSD licence, in
  `licenses/libsrt/UDT-LICENSE.txt`; the app's `libsrt/licenses/` carries it.
- The library links OpenSSL 3 (Apache License 2.0) statically for SRT
  encryption, as the bundled FFmpeg does; the app's `libsrt/licenses/`
  carries OpenSSL's licence.

## ONNX Runtime

The Linux app runs its on-device models (plan 278 F3a) with ONNX Runtime by
Microsoft, https://github.com/microsoft/onnxruntime.

- Files: the Linux package's `resources/onnxruntime/`, Microsoft's unmodified
  1.31.1 `onnxruntime-linux-x64` release library, fetched and checked against
  its SHA-256 by `scripts/fetch-onnxruntime.mjs` (pin in
  `vendor/onnxruntime/pin.json`).
- Licence: MIT, in `resources/onnxruntime/LICENSE`; the libraries it includes
  are listed with their licences in `resources/onnxruntime/ThirdPartyNotices.txt`,
  and the archive and its SHA-256 are in `resources/onnxruntime/SOURCE.txt`.

## PP-OCRv5 text recognition models

Point on Linux (plan 274) finds words on the screen with two PP-OCRv5 mobile
models by PaddlePaddle, https://github.com/PaddlePaddle/PaddleOCR, in the ONNX
form RapidOCR publishes, https://github.com/RapidAI/RapidOCR (v3.10.0).

- Files: not in the app. The model store downloads them on first use into
  `models/point-ocr/` in the app data folder; their names, sizes, SHA-256 and
  sources are in `crates/videorc-backend/models/manifest.json`.
- Licence: Apache License 2.0; `LICENSE.txt` is downloaded with them.
