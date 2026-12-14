# WebP decoder fixtures

Generated from solid RGBA colors with Pillow/libwebp, without external
image sources. Canvas size is 4x4, delays 80/120 ms, infinite repetition.

- `two.webp`: lossless red, then translucent blue with SOURCE replacement.
- `lossy.webp`: the same colors/timing with lossy image payloads.
- `blend.webp`: the second ANMF's blend bit is changed to OVER.
- `partial.webp`: red canvas, blue 2x2 at (2,2) disposed to background,
  then green 2x2 at (0,0). Delays are 80/120/120 ms.
- `still.webp`: one opaque green lossless image.

Partial frames use independently encoded 2x2 lossless payloads in valid
ANMF chunks. The background hint is transparent black. Tests also derive
finite repetition, zero delay and over-budget variants from these files.
These test-only container edits verify decoder behavior; production WebP
container parsing remains in WIC, ImageIO or the portable codec.
