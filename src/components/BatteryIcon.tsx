/**
 * The battery mark, filled in proportion to the charge like the one in the Windows taskbar, with a bolt beside it while it
 * charges (build 200; Richard, 2026-12-20: « i also want a continuous battery icon just like how original windows is
 * like »). Before, three stock icons stood for under 30, 30 to 70 and over 70 percent.
 */
import { forwardRef, type SVGProps } from "react";
import type { LucideIcon } from "lucide-react";

/** Pure. Width of the fill inside the 12-unit body: none at 0, all of it at 100, and never a sliver too thin to see. */
export function batteryFill(percent: number | null): number {
  if (percent === null || !Number.isFinite(percent)) return 12;
  const p = Math.min(100, Math.max(0, percent));
  return p <= 0 ? 0 : Math.max(1, Math.round(p * 12) / 100);
}

type Props = SVGProps<SVGSVGElement> & { size?: number | string; strokeWidth?: number | string };

const made = new Map<string, LucideIcon>();

/** One component per whole percent and charging state (kept, so the mark is not mounted anew on every sample). */
export function batteryIconFor(percent: number | null, charging: boolean): LucideIcon {
  const whole = percent === null ? null : Math.round(percent);
  const key = `${whole}:${charging}`;
  const have = made.get(key);
  if (have) return have;
  const width = batteryFill(whole);
  const Icon = forwardRef<SVGSVGElement, Props>(function BatteryIcon({ size = 24, strokeWidth = 2, ...rest }, ref) {
    // Charging: the bolt stands to the left of the battery, outside it (build 207; Richard, 2026-12-20, after
    // seeing it inside at the left). The mark is a third wider then, so the battery itself keeps its size.
    const wide = charging ? 8 : 0;
    const px = typeof size === "number" ? size : parseFloat(size) || 24;
    return (
      <svg ref={ref} width={(px * (24 + wide)) / 24} height={px} viewBox={`${-wide} 0 ${24 + wide} 24`} fill="none" stroke="currentColor" strokeWidth={strokeWidth} strokeLinecap="round" strokeLinejoin="round" data-battery-fill={width} data-battery-charging={charging ? "" : undefined} {...rest}>
        <rect x="2" y="7" width="16" height="10" rx="2" />
        <line x1="22" y1="11" x2="22" y2="13" />
        {width > 0 && <rect x="4" y="9" width={width} height="6" rx="0.6" fill="currentColor" stroke="none" />}
        {charging && <path d="M11.5 5.5 7 12.6h4l-1.5 5.9 5.5-7.6h-4z" transform="translate(-13.3 1.2) scale(0.9)" fill="currentColor" stroke="none" />}
      </svg>
    );
  });
  made.set(key, Icon as unknown as LucideIcon);
  return Icon as unknown as LucideIcon;
}
