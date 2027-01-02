import { useId, useRef, useState, type ReactNode } from "react";

interface CardProps {
  /** Heading above the group, as macOS System Settings labels its groups. */
  title?: string;
  /** Optional line under the heading. */
  hint?: string;
  /** Anchor used by the settings search to jump here. */
  id?: string;
  children: ReactNode;
}

export function Card({ title, hint, id, children }: CardProps) {
  if (!title) return <section id={id} className="card">{children}</section>;
  return (
    <section id={id} className="card-group" aria-label={title}>
      <div className="card-heading">
        <h2 className="card-title">{title}</h2>
        {hint ? <p className="card-hint">{hint}</p> : null}
      </div>
      <div className="card">{children}</div>
    </section>
  );
}

interface RowProps {
  id?: string;
  label: string;
  hint?: string;
  icon?: ReactNode;
  stacked?: boolean;
  children: ReactNode;
}

export function Row({ id, label, hint, icon, stacked, children }: RowProps) {
  return (
    <div id={id} className={stacked ? "row row-stacked" : "row"}>
      {icon ? <span className="row-icon">{icon}</span> : null}
      <div className="row-text">
        <span className="row-label">{label}</span>
        {hint ? <span className="row-hint">{hint}</span> : null}
      </div>
      <div className="row-control">{children}</div>
    </div>
  );
}

interface SubRowProps extends Omit<RowProps, "icon"> {
  /** Whether the option it depends on is on; the row folds away while it is off. */
  open: boolean;
}

/**
 * An option that only makes sense while the row above it is on. It stays
 * mounted so it can fold open and shut, and is `inert` while folded so the
 * keyboard and screen readers skip it.
 */
export function SubRow({ open, id, ...row }: SubRowProps) {
  return (
    <div id={id} className="row-sub" data-open={open} inert={!open}>
      <div className="row-sub-clip">
        <Row {...row} />
      </div>
    </div>
  );
}

interface ToggleProps {
  /** Undefined while an inherited system value is still being read. */
  checked: boolean | undefined;
  label: string;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

export function Toggle({ checked, label, disabled = false, onChange }: ToggleProps) {
  const pending = checked === undefined;
  return (
    <button
      type="button"
      role={pending ? undefined : "switch"}
      aria-checked={checked}
      aria-label={label}
      aria-busy={pending || undefined}
      disabled={pending || disabled}
      className="toggle"
      onClick={() => { if (!pending && !disabled) onChange(!checked); }}
    >
      {pending ? <span className="toggle-pending" aria-hidden="true">…</span> : <span className="toggle-knob" />}
    </button>
  );
}

interface SliderProps {
  value: number;
  min: number;
  max: number;
  label: string;
  unit?: string;
  step?: number;
  /** Shows the value its own way (overrides `unit`). */
  format?: (value: number) => string;
  disabled?: boolean;
  onChange: (value: number) => void;
}

export function Slider({ value, min, max, label, unit = "px", step = 1, format, disabled, onChange }: SliderProps) {
  const filled = ((value - min) / (max - min)) * 100;
  const text = format ? format(value) : `${value} ${unit}`;
  return (
    <div className="slider">
      <input
        type="range"
        aria-label={label}
        min={min}
        max={max}
        step={step}
        value={value}
        aria-valuetext={text}
        disabled={disabled}
        style={{ "--filled": `${filled}%` } as React.CSSProperties}
        onChange={(event) => onChange(Number(event.target.value))}
      />
      <output className="slider-value" aria-hidden="true">{text}</output>
    </div>
  );
}

interface SelectProps<T extends string> {
  value: T;
  label: string;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
}

/** Native popup and keyboard navigation, styled like the other Settings controls. */
export function Select<T extends string>({ value, label, options, onChange }: SelectProps<T>) {
  return <span className="select-wrap">
    <select className="select-control" aria-label={label} value={value}
      onChange={(event) => onChange(event.target.value as T)}>
      {options.map((option) => <option key={option.value} value={option.value} dir="auto">{option.label}</option>)}
    </select>
    <svg className="select-chevron" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
      <path d="m4 6 4 4 4-4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  </span>;
}

interface VisualChoicesProps<T extends string> {
  label: string;
  value: T;
  hideLabel?: boolean;
  /** Wrap into rows of this many; one row by default. */
  columns?: number;
  options: readonly { value: T; label: string; preview: ReactNode; detail?: string }[];
  onChange: (value: T) => void;
}

/** Native radios provide arrow-key navigation without extra listeners or state. */
export function VisualChoices<T extends string>({ label, value, hideLabel, columns, options, onChange }: VisualChoicesProps<T>) {
  const name = useId();
  return (
    <fieldset className="visual-setting">
      <legend className={hideLabel ? "sr-only" : "visual-legend"}>{label}</legend>
      <div className="visual-choices" style={{ gridTemplateColumns: `repeat(${columns ?? options.length}, minmax(0, 1fr))` }}>
        {options.map((option) => (
          <label className="visual-choice" key={option.value}>
            <input type="radio" name={name} value={option.value} checked={value === option.value}
              onChange={() => onChange(option.value)} />
            <span className="visual-choice-body">
              <span className="visual-preview" aria-hidden="true">{option.preview}</span>
              <span className="visual-choice-label">{option.label}
                <span className="visual-check" aria-hidden="true">
                <svg viewBox="0 0 16 16" width="12" height="12"><path d="m4 8 2.5 2.5L12 5" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
                </span>
              </span>
              {option.detail ? <span className="visual-choice-detail">{option.detail}</span> : null}
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}

interface SegmentedProps<T extends string> {
  value: T;
  label: string;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
}

export function Segmented<T extends string>({ value, label, options, onChange }: SegmentedProps<T>) {
  const name = useId();
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <label key={option.value} className="segment">
          <input type="radio" className="sr-only" name={name} value={option.value}
            checked={option.value === value} onChange={() => onChange(option.value)} />
          <span>{option.label}</span>
        </label>
      ))}
    </div>
  );
}

interface StepperProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  label: string;
  format?: (value: number) => string;
  onChange: (value: number) => void;
}

/** − value + buttons, as Nexus' stepper rows. */
export function Stepper({ value, min, max, step = 1, label, format, onChange }: StepperProps) {
  const set = (next: number) => onChange(Math.min(max, Math.max(min, Math.round(next / step) * step)));
  return (
    <div className="stepper" role="group" aria-label={label}>
      <button type="button" className="stepper-button" aria-label="−" disabled={value <= min}
        onClick={() => set(value - step)}>−</button>
      <output className="stepper-value">{format ? format(value) : value}</output>
      <button type="button" className="stepper-button" aria-label="+" disabled={value >= max}
        onClick={() => set(value + step)}>+</button>
    </div>
  );
}

interface OrderedEntry { id: string; enabled: boolean }
interface ListEditorProps {
  items: readonly OrderedEntry[];
  names: Record<string, string>;
  upLabel: string;
  downLabel: string;
  dragLabel?: string;
  addSpacerLabel?: string;
  removeSpacerLabel?: string;
  resetLabel?: string;
  onReset?: () => void;
  reorder?: boolean;
  onChange: (items: OrderedEntry[]) => void;
}

/** Reordering duplicates works by index, not by the shared spacer ID. */
export function moveListEntry(items: readonly OrderedEntry[], from: number, to: number): OrderedEntry[] {
  if (!Number.isInteger(from) || !Number.isInteger(to) || from < 0 || from >= items.length || to < 0 || to >= items.length || from === to) return [...items];
  const next = [...items];
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item);
  return next;
}

function EntryGlyph({ id }: { id: string }) {
  const paths: Record<string, string> = {
    logo: "M3 5h8v7H3zM13 5h8v7h-8zM3 14h8v7H3zM13 14h8v7h-8z",
    workspaces: "M4 5h16v11H4zM8 20h8M12 16v4",
    spacer: "M4 7v10M20 7v10M7 12h10M7 12l3-3M7 12l3 3M17 12l-3-3M17 12l-3 3",
    activeWindow: "M3 5h18v14H3zM3 9h18M7 13h9",
    tray: "M6 15l6-6 6 6",
    weather: "M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0",
    music: "M9 18V5l11-2v13M9 9l11-2M9 18c0 3-6 4-6 1s6-4 6-1M20 16c0 3-6 4-6 1s6-4 6-1",
    clock: "M12 6v6l4 2M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0",
    statusIcons: "M3 6h5m4 0h9M3 12h11m4 0h3M3 18h3m4 0h11M8 3v6M14 9v6M6 15v6",
    power: "M12 3v9M6 6a9 9 0 1 0 12 0",
    lockStatus: "M6 10h12v11H6zM8 10V6a4 4 0 0 1 8 0v4",
    audio: "M3 9h4l5-4v14l-5-4H3zM15 9a4 4 0 0 1 0 6M18 6a8 8 0 0 1 0 12",
    microphone: "M9 4a3 3 0 0 1 6 0v8a3 3 0 0 1-6 0zM5 11a7 7 0 0 0 14 0M12 18v4",
    kbLayout: "M3 6h18v12H3zM6 9h.01M10 9h.01M14 9h.01M18 9h.01M7 14h10",
    network: "M3 8a14 14 0 0 1 18 0M6 12a9 9 0 0 1 12 0M9 16a4 4 0 0 1 6 0M12 20h.01",
    bluetooth: "M12 3v18l6-6-12-9M6 18 18 9l-6-6",
    battery: "M3 7h16v10H3zM21 10v4M6 10h10v4H6z",
  };
  return <svg className="editor-glyph" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d={paths[id] ?? "M5 5h14v14H5z"} />
  </svg>;
}

/** A live schematic plus an ordered list. Drop only inside this editor;
 * focused handles also support arrow keys, without changing a toggle. */
export function ListEditor({ items, names, upLabel, downLabel, dragLabel, addSpacerLabel, removeSpacerLabel, resetLabel, onReset, reorder = true, onChange }: ListEditorProps) {
  const dragged = useRef<number | null>(null);
  const editor = useRef<HTMLDivElement>(null);
  const handles = useRef<(HTMLButtonElement | null)[]>([]);
  const [over, setOver] = useState<number | null>(null);
  const move = (from: number, to: number, focus = false) => {
    if (from === to || to < 0 || to >= items.length) return;
    onChange(moveListEntry(items, from, to));
    if (focus) requestAnimationFrame(() => handles.current[to]?.focus());
  };
  const clear = () => { dragged.current = null; setOver(null); };
  const rowAt = (x: number, y: number) => {
    const row = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-order-index]");
    if (!row || !editor.current?.contains(row)) return null;
    const index = Number(row.dataset.orderIndex);
    return Number.isInteger(index) && index >= 0 && index < items.length ? index : null;
  };
  return (
    <div className="ordered-editor" ref={editor}>
      <div className="ordered-preview" aria-hidden="true">
        {items.filter(item => item.enabled).map((item, index) =>
          <span key={`${item.id}-${index}`} className={`preview-slot ${item.id === "spacer" ? "preview-spacer" : ""}`}
            title={names[item.id] ?? item.id}><EntryGlyph id={item.id}/></span>)}
      </div>
      <ol className="list-editor">
        {items.map((item, index) => {
          const label = names[item.id] ?? item.id;
          return <li key={`${item.id}-${index}`} className="list-item" data-enabled={item.enabled}
            data-order-index={index} data-drop-target={over === index || undefined}>
            {reorder && <button type="button" className="editor-handle"
              ref={el => { handles.current[index] = el; }}
              aria-label={`${dragLabel ?? upLabel + " / " + downLabel}: ${label}`}
              title={`${dragLabel ?? upLabel + " / " + downLabel} · ↑ ↓`} aria-keyshortcuts="ArrowUp ArrowDown"
              onPointerDown={event => {
                if (event.button !== 0 || !event.isPrimary) return;
                dragged.current = index;
                setOver(index);
                event.currentTarget.setPointerCapture(event.pointerId);
              }}
              onPointerMove={event => {
                if (dragged.current !== null && event.currentTarget.hasPointerCapture(event.pointerId)) {
                  setOver(rowAt(event.clientX, event.clientY));
                }
              }}
              onPointerUp={event => {
                if (dragged.current === null) return;
                const target = rowAt(event.clientX, event.clientY);
                if (target !== null) move(dragged.current, target);
                clear();
                if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
              }}
              onPointerCancel={clear}
              onLostPointerCapture={clear}
              onKeyDown={event => {
                if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
                event.preventDefault();
                move(index, index + (event.key === "ArrowUp" ? -1 : 1), true);
              }}><svg viewBox="0 0 16 20" aria-hidden="true" fill="currentColor">
                {[4, 10, 16].map(y => <g key={y}><circle cx="5" cy={y} r="1.45"/><circle cx="11" cy={y} r="1.45"/></g>)}
              </svg></button>}
            <span className="editor-item-glyph"><EntryGlyph id={item.id}/></span>
            <span className="list-name">{label}</span>
            {removeSpacerLabel && item.id === "spacer" && <button type="button" className="editor-remove" aria-label={removeSpacerLabel}
              title={removeSpacerLabel} onClick={() => onChange(items.filter((_, n) => n !== index))}>×</button>}
            <Toggle checked={item.enabled} label={label}
              onChange={(enabled) => onChange(items.map((other, i) => i === index ? { ...other, enabled } : other))} />
          </li>;
        })}
      </ol>
      <div className="editor-footer">
        {addSpacerLabel && items.filter(item => item.id === "spacer").length < 8 &&
          <button className="editor-add" type="button" onClick={() => onChange([...items, { id: "spacer", enabled: true }])}><span aria-hidden="true">+</span>{addSpacerLabel}</button>}
        {resetLabel && onReset && <button className="editor-add editor-reset" type="button" onClick={onReset}>{resetLabel}</button>}
      </div>
    </div>
  );
}

interface ColourInputProps {
  value: string;
  label: string;
  onChange: (value: string) => void;
}

export function ColourInput({ value, label, onChange }: ColourInputProps) {
  return (
    <label className="colour-input">
      <input type="color" aria-label={label} value={/^#[0-9a-f]{6}$/i.test(value) ? value : "#9ccbfb"}
        onChange={(event) => onChange(event.target.value)} />
      <span>{value}</span>
    </label>
  );
}
