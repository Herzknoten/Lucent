// A canvas spectrum (rounded bars) fed by lib/spectrum.ts. Colour comes from the element's CSS `color`, so a
// tint or theme variable works. It eases toward the levels each frame, settles to a flat line when they stop, and
// stops drawing while the window is hidden.

import { useEffect, useRef } from "react";
import { BANDS, spectrumNow } from "../lib/spectrum";

export function Spectrum(props: {
  /** Bars drawn (the 16 bands are averaged into fewer, or interpolated across more). */
  bars?: number;
  /** Bars grow from the middle both ways (otherwise from the bottom). */
  mirror?: boolean;
  /** Gap between bars, CSS px. */
  gap?: number;
  className?: string;
  style?: React.CSSProperties;
  /** Called every frame with the bass energy 0..1 (for pulses elsewhere). */
  onBass?: (bass: number) => void;
}) {
  const ref = useRef<HTMLCanvasElement | null>(null);
  const onBass = useRef(props.onBass);
  onBass.current = props.onBass;
  const { bars = BANDS, mirror = false, gap = 2 } = props;
  useEffect(() => {
    const canvas = ref.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const shown = new Float32Array(bars);
    let color = getComputedStyle(canvas).color;
    let frame = 0;
    let raf = 0;
    const draw = () => {
      raf = requestAnimationFrame(draw);
      if (document.hidden) return;
      const dpr = window.devicePixelRatio || 1;
      const w = Math.max(1, Math.round(canvas.clientWidth * dpr));
      const h = Math.max(1, Math.round(canvas.clientHeight * dpr));
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      if (++frame % 60 === 0) color = getComputedStyle(canvas).color;
      const { levels, bass } = spectrumNow();
      onBass.current?.(bass);
      ctx.clearRect(0, 0, w, h);
      ctx.fillStyle = color;
      const g = gap * dpr;
      const bw = Math.max(1, (w - g * (bars - 1)) / bars);
      for (let i = 0; i < bars; i++) {
        let v = 0;
        if (bars <= BANDS) {
          // Average the bands this bar covers.
          const a = Math.floor((i * BANDS) / bars);
          const b = Math.max(a + 1, Math.floor(((i + 1) * BANDS) / bars));
          for (let k = a; k < b; k++) v += levels[k];
          v /= b - a;
        } else {
          // More bars than bands: interpolate between neighbours.
          const pos = (i * (BANDS - 1)) / (bars - 1);
          const k = Math.floor(pos);
          v = levels[k] + (levels[Math.min(BANDS - 1, k + 1)] - levels[k]) * (pos - k);
        }
        shown[i] += (v - shown[i]) * 0.35;
        const bh = Math.max(Math.min(bw, 2.5 * dpr), shown[i] * h);
        const x = i * (bw + g);
        const y = mirror ? (h - bh) / 2 : h - bh;
        const r = Math.min(bw / 2, bh / 2);
        ctx.beginPath();
        if (ctx.roundRect) ctx.roundRect(x, y, bw, bh, r);
        else ctx.rect(x, y, bw, bh);
        ctx.fill();
      }
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [bars, mirror, gap]);
  // A canvas with only left/right insets keeps its intrinsic 300 px: the wrapper takes the box, the canvas fills it.
  return (
    <div aria-hidden className={props.className} style={{ pointerEvents: "none", ...props.style }}>
      <canvas ref={ref} className="block h-full w-full" />
    </div>
  );
}
