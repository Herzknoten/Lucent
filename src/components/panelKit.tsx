/**
 * Shared building blocks for the control center's sub-pages (Audio & video, the agent inbox, …), so the pages
 * added since build 90 read like the original Herzbar panels: cards with a clear header, one type scale (12 px
 * titles, 11.5 px rows, 10.5 px hints), switches instead of raw checkboxes, styled dropdowns, sliders with a
 * value readout, and a sentence where a feature is missing instead of rows that silently vanish.
 * Styles: `.lb-pcard`, `.lb-switch`, `.lb-select`, `.lb-seg` in index.css.
 */
import { ChevronDown } from "lucide-react";
import { useState, type ReactNode } from "react";
import { rangeStyle } from "./ui";

export function PanelCard(props: { icon?: ReactNode; title: ReactNode; subtitle?: ReactNode; actions?: ReactNode; children?: ReactNode; testId?: string; tone?: "accent" }) {
  return (
    <section data-testid={props.testId} className="lb-pcard" data-tone={props.tone}>
      <header className="flex min-h-[22px] items-center gap-2">
        {props.icon && <span className="flex shrink-0 items-center lb-muted">{props.icon}</span>}
        <div className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-[12px] font-semibold leading-tight">{props.title}</span>
          {props.subtitle && <span className="truncate text-[10.5px] leading-tight lb-muted">{props.subtitle}</span>}
        </div>
        {props.actions && <div className="flex shrink-0 items-center gap-1">{props.actions}</div>}
      </header>
      {props.children}
    </section>
  );
}

/** One setting: label on the left, its control on the right. */
export function SettingRow(props: { label: ReactNode; hint?: ReactNode; children: ReactNode; htmlFor?: string }) {
  return (
    <div className="flex min-h-[28px] items-center gap-3">
      <div className="flex min-w-0 flex-1 flex-col">
        <label htmlFor={props.htmlFor} className="truncate text-[11.5px] leading-tight">
          {props.label}
        </label>
        {props.hint && <span className="text-[10.5px] leading-tight lb-muted">{props.hint}</span>}
      </div>
      <div className="flex min-w-0 shrink-0 items-center justify-end gap-1.5">{props.children}</div>
    </div>
  );
}

export function Switch(props: { checked: boolean; onChange: (v: boolean) => void; label: string; testId?: string; disabled?: boolean }) {
  return (
    <button
      type="button"
      role="switch"
      data-testid={props.testId}
      aria-checked={props.checked}
      aria-label={props.label}
      disabled={props.disabled}
      className="lb-switch lb-focus"
      onClick={() => props.onChange(!props.checked)}
    >
      <span aria-hidden="true" />
    </button>
  );
}

export function Select<T extends string | number>(props: {
  value: T | "";
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
  label: string;
  testId?: string;
  disabled?: boolean;
  title?: string;
  wide?: boolean;
  placeholder?: string;
}) {
  const numeric = typeof props.options[0]?.value === "number";
  return (
    <span className={`lb-select ${props.wide ? "w-full" : "w-[150px]"}`}>
      <select
        data-testid={props.testId}
        aria-label={props.label}
        title={props.title}
        disabled={props.disabled}
        value={props.value}
        onChange={(e) => props.onChange((numeric ? Number(e.target.value) : e.target.value) as T)}
        className="lb-focus"
      >
        {props.value === "" && <option value="">{props.placeholder ?? ""}</option>}
        {props.options.map((o) => (
          <option key={String(o.value)} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronDown size={12} aria-hidden="true" />
    </span>
  );
}

/** A labelled slider with its value on the right: « Brightness ……… 64 % ». */
export function SliderRow(props: {
  icon?: ReactNode;
  label: string;
  value: number;
  min?: number;
  max?: number;
  step?: number;
  onChange: (v: number) => void;
  format?: (v: number) => string;
  testId?: string;
  disabled?: boolean;
}) {
  const { min = 0, max = 100 } = props;
  return (
    <div className="flex flex-col gap-0.5" style={{ opacity: props.disabled ? 0.45 : 1 }}>
      <div className="flex items-center gap-1.5 text-[11.5px]">
        {props.icon && <span className="flex shrink-0 items-center lb-muted">{props.icon}</span>}
        <span className="min-w-0 flex-1 truncate">{props.label}</span>
        <span className="shrink-0 text-[11px] font-semibold tabular-nums lb-muted">{props.format ? props.format(props.value) : `${Math.round(props.value)}%`}</span>
      </div>
      <input
        type="range"
        data-testid={props.testId}
        min={min}
        max={max}
        step={props.step ?? 1}
        value={props.value}
        disabled={props.disabled}
        aria-label={props.label}
        onChange={(e) => props.onChange(Number(e.target.value))}
        className="lb-range w-full"
        style={rangeStyle(props.value, min, max)}
      />
    </div>
  );
}

/** Segmented control (projection mode, tabs inside a card). */
export function Segmented<T extends string>(props: { value: T; options: { value: T; label: string }[]; onChange: (v: T) => void; label: string; disabled?: boolean; testIdPrefix?: string; columns?: number }) {
  return (
    <div role="radiogroup" aria-label={props.label} className="lb-seg" style={{ gridTemplateColumns: `repeat(${props.columns ?? props.options.length}, minmax(0, 1fr))` }}>
      {props.options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          data-testid={props.testIdPrefix ? `${props.testIdPrefix}${o.value}` : undefined}
          aria-checked={props.value === o.value}
          disabled={props.disabled}
          className="lb-focus"
          onClick={() => props.value !== o.value && props.onChange(o.value)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Quiet sentence where a control would be: « No DDC/CI on this monitor ». */
export function EmptyNote(props: { icon?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex items-start gap-1.5 text-[10.5px] leading-snug lb-muted">
      {props.icon && <span className="mt-px flex shrink-0 items-center">{props.icon}</span>}
      <span>{props.children}</span>
    </div>
  );
}

/** Small ghost button for card header actions (« Make main », « Turn off »). */
export function GhostButton(props: { children: ReactNode; onClick: () => void; title?: string; testId?: string; disabled?: boolean; tone?: "accent" }) {
  return (
    <button type="button" data-testid={props.testId} title={props.title} disabled={props.disabled} className="lb-ghost lb-focus" data-tone={props.tone} onClick={props.onClick}>
      {props.children}
    </button>
  );
}

/** A fold inside a card for the rarely touched controls (camera picture settings). */
export function Disclosure(props: { label: string; children: ReactNode; testId?: string; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(!!props.defaultOpen);
  return (
    <div className="flex flex-col gap-2">
      <button type="button" data-testid={props.testId} aria-expanded={open} className="lb-ghost lb-focus self-start" onClick={() => setOpen(!open)}>
        <ChevronDown size={12} style={{ transform: open ? "rotate(180deg)" : undefined, transition: "transform 140ms ease" }} />
        {props.label}
      </button>
      {open && props.children}
    </div>
  );
}

export const Divider = () => <div className="h-px" style={{ background: "var(--lb-track)" }} />;
